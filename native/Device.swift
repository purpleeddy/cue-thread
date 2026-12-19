import Darwin
import Foundation
import Metal

private func cpuName() -> String {
  var bytes = [CChar](repeating: 0, count: 128)
  var size = bytes.count
  guard sysctlbyname("machdep.cpu.brand_string", &bytes, &size, nil, 0) == 0 else {
    return "Apple Silicon"
  }
  return String(cString: bytes)
}

// HOST_CPU_LOAD_INFO can serve a cached reading twice during a short probe.
// Read per-core counters and aggregate the tick deltas across all processors.
struct CTCPUTicks {
  private let cores: Int
  private var busy: UInt64 = 0
  private var idle: UInt64 = 0

  init?(counters: UnsafeBufferPointer<integer_t>, cores: Int) {
    guard cores > 0, counters.count == cores * Int(CPU_STATE_MAX) else { return nil }
    self.cores = cores
    for (index, value) in counters.enumerated() {
      // Mach reports natural_t ticks through a signed integer_t buffer.
      let ticks = UInt64(UInt32(bitPattern: value))
      if index % Int(CPU_STATE_MAX) == Int(CPU_STATE_IDLE) {
        idle += ticks
      } else {
        busy += ticks
      }
    }
  }

  func load(since start: Self) -> Double? {
    guard cores == start.cores, busy >= start.busy, idle >= start.idle else { return nil }
    let active = busy - start.busy
    let total = active + (idle - start.idle)
    return total > 0 ? Double(active) / Double(total) : nil
  }
}

private func cpuTicks() -> CTCPUTicks? {
  let host = mach_host_self()
  defer { mach_port_deallocate(mach_task_self_, host) }
  var cores: natural_t = 0
  var values: processor_info_array_t?
  var count: mach_msg_type_number_t = 0
  let status = host_processor_info(
    host, PROCESSOR_CPU_LOAD_INFO, &cores, &values, &count)
  guard status == KERN_SUCCESS, let values else { return nil }
  // Release the Mach-allocated buffer after copying its counters into the two sums.
  defer {
    vm_deallocate(
      mach_task_self_, vm_address_t(bitPattern: values),
      vm_size_t(Int(count) * MemoryLayout<integer_t>.stride))
  }
  return CTCPUTicks(
    counters: UnsafeBufferPointer(start: values, count: Int(count)), cores: Int(cores))
}

private func availableBytes() -> UInt64 {
  let host = mach_host_self()
  defer { mach_port_deallocate(mach_task_self_, host) }
  var vm = vm_statistics64_data_t()
  var count = mach_msg_type_number_t(
    MemoryLayout.size(ofValue: vm) / MemoryLayout<integer_t>.stride)
  let result = withUnsafeMutablePointer(to: &vm) {
    $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
      host_statistics64(host, HOST_VM_INFO64, $0, &count)
    }
  }
  guard result == KERN_SUCCESS else { return 0 }
  // Inactive pages are only an estimate of reclaimable memory.
  return (UInt64(vm.free_count) + UInt64(vm.inactive_count)) * UInt64(vm_kernel_page_size)
}

// Local copy throughput is a proxy only. The post-install check measures inference.
private func copyThroughput(_ device: MTLDevice?) -> Double {
  let count = 8 * 1024 * 1024
  guard let gpu = device, let queue = gpu.makeCommandQueue(),
    let a = gpu.makeBuffer(length: count), let b = gpu.makeBuffer(length: count)
  else { return 0 }
  var rates: [Double] = []
  for _ in 0..<3 {
    guard let command = queue.makeCommandBuffer(), let encoder = command.makeBlitCommandEncoder()
    else { return 0 }
    for _ in 0..<8 {
      encoder.copy(from: a, sourceOffset: 0, to: b, destinationOffset: 0, size: count)
    }
    encoder.endEncoding()
    command.commit()
    command.waitUntilCompleted()
    let duration = command.gpuEndTime - command.gpuStartTime
    guard command.status == .completed, duration > 0 else { return 0 }
    rates.append(Double(count * 8) / duration / 1e9)
  }
  // A single cold command or scheduling delay should not set the throughput class.
  return rates.sorted()[1]
}

@_cdecl("ct_device")
public func ctDevice(_ output: UnsafeMutablePointer<UInt8>, _ capacity: Int) -> Int {
  autoreleasepool {
    let info = ProcessInfo.processInfo
    let gpu = MTLCreateSystemDefaultDevice()
    let before = cpuTicks()
    let bandwidth = copyThroughput(gpu)
    var checksum: UInt64 = 1
    var durations: [UInt64] = []
    for _ in 0..<3 {
      let start = DispatchTime.now().uptimeNanoseconds
      for i in 1...1_000_000 { checksum = (checksum &* 1_664_525) ^ UInt64(i) }
      durations.append(DispatchTime.now().uptimeNanoseconds - start)
    }
    let nanos = durations.sorted()[1]
    Thread.sleep(forTimeInterval: 0.18)
    let load = before.flatMap { cpuTicks()?.load(since: $0) } ?? -1
    var pressure: Int32 = 0
    var size = MemoryLayout.size(ofValue: pressure)
    _ = sysctlbyname("kern.memorystatus_vm_pressure_level", &pressure, &size, nil, 0)
    let result: [String: Any] = [
      "cpu": cpuName(), "cores": info.activeProcessorCount, "total": info.physicalMemory,
      "available": availableBytes(), "pressure": Int(pressure), "load": load,
      "hot": info.thermalState == .serious || info.thermalState == .critical,
      "gpu": gpu?.name ?? "", "budget": gpu?.recommendedMaxWorkingSetSize ?? 0,
      "bandwidth": bandwidth, "cpu_ns": nanos, "checksum": checksum,
    ]
    guard let data = try? JSONSerialization.data(withJSONObject: result), data.count <= capacity
    else { return 0 }
    data.copyBytes(to: output, count: data.count)
    return data.count
  }
}
