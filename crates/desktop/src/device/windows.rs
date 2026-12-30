use super::{Device, InferenceLimits, Time, Times, affinity_limits, graphics, load, physical_mask};
use ::windows::{
    Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SystemProcessorPerformanceInformation,
    },
    Win32::System::{
        Registry::*, SystemInformation::*, Threading::*,
        WindowsProgramming::SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
    },
    core::w,
};
use std::{path::PathBuf, thread, time::Duration};

fn processor() -> Option<String> {
    let mut name = [0u16; 256];
    let mut bytes = size_of_val(&name) as u32;
    // SAFETY: Both keys are static NUL-terminated strings. Buffer size is in bytes.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(name.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
    }
    let name = String::from_utf16_lossy(&name)
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    (!name.is_empty()).then_some(name)
}

fn affinity() -> Option<(usize, usize)> {
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: This process's pseudo-handle and two writable masks are valid.
    unsafe {
        GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system).ok()?;
    }
    (process != 0 && process & system == process).then_some((process, system))
}

fn physical_masks() -> Option<Vec<usize>> {
    let mut bytes = 0;
    // SAFETY: The first call queries the byte count. The second receives a
    // correctly aligned, fully initialized array of that exact size.
    unsafe {
        let _ = GetLogicalProcessorInformation(None, &mut bytes);
        let size = size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>() as u32;
        if bytes == 0 || !bytes.is_multiple_of(size) {
            return None;
        }
        let mut rows =
            vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default(); (bytes / size) as usize];
        GetLogicalProcessorInformation(Some(rows.as_mut_ptr()), &mut bytes).ok()?;
        Some(
            rows.into_iter()
                .filter(|r| r.Relationship == RelationProcessorCore)
                .map(|r| r.ProcessorMask)
                .collect(),
        )
    }
}

pub fn inference_limits() -> Option<InferenceLimits> {
    let (allowed, system) = affinity()?;
    // SAFETY: ALL_PROCESSOR_GROUPS is a supported sentinel. A single
    // affinity mask must describe every active CPU for this comparison.
    if allowed == system
        || unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } != system.count_ones()
    {
        return None;
    }
    let masks = physical_masks()?;
    if affinity()? != (allowed, system) {
        return None;
    }
    affinity_limits(allowed, system, &masks)
}

fn times(count: usize) -> Option<Times> {
    let mut times = vec![SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION::default(); count];
    let bytes = size_of_val(times.as_slice()) as u32;
    let mut returned = 0;
    // SAFETY: SystemProcessorPerformanceInformation fills one native record
    // per logical processor. Reject topology changes during sampling.
    unsafe {
        NtQuerySystemInformation(
            SystemProcessorPerformanceInformation,
            times.as_mut_ptr().cast(),
            bytes,
            &mut returned,
        )
        .ok()
        .ok()?;
    }
    if returned != bytes {
        return None;
    }
    times
        .into_iter()
        .enumerate()
        .map(|(index, time)| {
            let total = time
                .KernelTime
                .checked_add(time.UserTime)?
                .try_into()
                .ok()?;
            Some((
                index as u32,
                Time {
                    total,
                    idle: time.IdleTime.try_into().ok()?,
                },
            ))
        })
        .collect()
}

fn sample() -> Option<(u32, f64)> {
    // SAFETY: ALL_PROCESSOR_GROUPS is a supported sentinel. The mask and
    // topology APIs below describe only one group.
    let processor_count = || unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    let count = processor_count();
    if count == 0 || count > usize::BITS {
        return None;
    }
    let (allowed, _) = affinity()?;
    // Keep a valid physical core count when performance counters are unavailable.
    let first = times(count as usize).unwrap_or_default();
    thread::sleep(Duration::from_millis(200));
    let last = times(count as usize).unwrap_or_default();
    if processor_count() != count || affinity()?.0 != allowed {
        return None;
    }
    let selected = (0..usize::BITS).filter(|cpu| (1usize << cpu) & allowed != 0);
    Some((
        physical_masks().map_or(0, |masks| physical_mask(allowed, masks)),
        load(&first, &last, selected).unwrap_or(-1.),
    ))
}

pub(super) fn measure() -> Device {
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: The OS gets a correctly sized record and a bounded UTF-16 buffer.
    let mut system = [0u16; 1024];
    let length = unsafe {
        if GlobalMemoryStatusEx(&mut memory).is_err() {
            memory = Default::default();
        }
        GetSystemDirectoryW(Some(&mut system)) as usize
    };
    let gpu = system
        .get(..length)
        .and_then(|s| graphics(&PathBuf::from(String::from_utf16_lossy(s)).join("nvidia-smi.exe")));
    let (cores, load) = sample().unwrap_or((0, -1.));
    Device {
        cpu: processor().unwrap_or_else(|| std::env::consts::ARCH.into()),
        gpu: gpu.unwrap_or_default(),
        total: memory.ullTotalPhys,
        available: memory.ullAvailPhys,
        cores,
        load,
    }
}
