//! Safetensors are processed in file order. At most one acoustic matrix and
//! its three quantized tensors are resident, regardless of decoder size.
use super::Result;
use safetensors::tensor::{Dtype, Metadata, TensorInfo};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
};

pub fn header(reader: &mut impl Read, file_len: u64) -> Result<Metadata> {
    let mut size = [0; 8];
    reader.read_exact(&mut size)?;
    let size = u64::from_le_bytes(size);
    if size > 1024 * 1024 {
        return Err("Safetensors header exceeds 1 MiB".into());
    }
    let mut header = vec![0; size as usize];
    reader.read_exact(&mut header)?;
    // Metadata checks contiguous offsets, shapes and dtype sizes.
    let metadata: Metadata = serde_json::from_slice(&header)?;
    if file_len.checked_sub(8 + size) != Some(metadata.data_len() as u64) {
        return Err("Safetensors file length mismatch".into());
    }
    Ok(metadata)
}

fn layout(source: &Metadata) -> Result<(Metadata, BTreeSet<String>)> {
    let mut tensors = Vec::new();
    let mut offset = 0;
    let mut push = |name: String, dtype: Dtype, shape: Vec<usize>, bytes: usize| {
        tensors.push((
            name,
            TensorInfo {
                dtype,
                shape,
                data_offsets: (offset, offset + bytes),
            },
        ));
        offset += bytes;
    };
    let mut layers = BTreeSet::new();
    for key in source.offset_keys() {
        let tensor = source.info(&key).unwrap();
        // In the pinned model every rank-two acoustic weight belongs to a
        // linear (including conv_out). Convolutions are 4D, layer norms 1D.
        if let Some(layer) = key.strip_suffix(".weight")
            && layer.starts_with("audio_tower.")
            && let &[rows, cols] = tensor.shape.as_slice()
        {
            if source.info(&format!("{layer}.scales")).is_some()
                || source.info(&format!("{layer}.biases")).is_some()
            {
                return Err("Acoustic layer already quantized".into());
            }
            if tensor.dtype != Dtype::BF16
                || !(1..=8192).contains(&rows)
                || !(64..=8192).contains(&cols)
                || !cols.is_multiple_of(64)
            {
                return Err("Unsupported acoustic linear weight".into());
            }
            layers.insert(layer.to_owned());
            push(key.clone(), Dtype::U32, vec![rows, cols / 4], rows * cols);
            for suffix in ["scales", "biases"] {
                push(
                    format!("{layer}.{suffix}"),
                    Dtype::BF16,
                    vec![rows, cols / 64],
                    rows * cols / 64 * 2,
                );
            }
        } else {
            let (start, end) = tensor.data_offsets;
            push(key, tensor.dtype, tensor.shape.clone(), end - start);
        }
    }
    if layers.is_empty() {
        return Err("No acoustic linear layers found".into());
    }
    Ok((Metadata::new(source.metadata().clone(), tensors)?, layers))
}

pub fn convert(
    reader: &mut impl Read,
    file_len: u64,
    writer: &mut impl Write,
    quantize: impl Fn(usize, usize, &[u8]) -> Result<[Vec<u8>; 3]>,
) -> Result<BTreeSet<String>> {
    let source = header(reader, file_len)?;
    let (target, layers) = layout(&source)?;
    let mut bytes = serde_json::to_vec(&target)?;
    bytes.resize(bytes.len().next_multiple_of(8), b' ');
    writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
    writer.write_all(&bytes)?;
    let mut buffer = vec![0u8; 1024 * 1024];
    for key in source.offset_keys() {
        let tensor = source.info(&key).unwrap();
        let (start, end) = tensor.data_offsets;
        let mut remaining = end - start;
        if key
            .strip_suffix(".weight")
            .is_some_and(|name| layers.contains(name))
        {
            let rows = tensor.shape[0];
            let cols = tensor.shape[1];
            let mut data = vec![0; remaining];
            reader.read_exact(&mut data)?;
            let [packed, scales, biases] = quantize(rows, cols, &data)?;
            if packed.len() != rows * cols
                || scales.len() != rows * cols / 32
                || biases.len() != scales.len()
            {
                return Err("Invalid quantized tensor size".into());
            }
            for bytes in [packed, scales, biases] {
                writer.write_all(&bytes)?;
            }
        } else {
            while remaining > 0 {
                let size = remaining.min(buffer.len());
                reader.read_exact(&mut buffer[..size])?;
                writer.write_all(&buffer[..size])?;
                remaining -= size;
            }
        }
    }
    writer.flush()?;
    Ok(layers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use safetensors::tensor::{SafeTensors, TensorView, serialize};

    fn fixture(extra: Option<&str>) -> Vec<u8> {
        let matrix = TensorView::new(Dtype::BF16, vec![2, 64], &[17; 256]).unwrap();
        let bias = TensorView::new(Dtype::BF16, vec![2], &[21; 4]).unwrap();
        let conv = TensorView::new(Dtype::BF16, vec![2, 3, 3, 1], &[37; 36]).unwrap();
        let mut tensors = vec![
            ("audio_tower.proj1.weight", matrix.clone()),
            ("audio_tower.proj1.bias", bias.clone()),
            ("audio_tower.conv2d1.weight", conv),
            ("model.layers.0.weight", matrix),
        ];
        if let Some(name) = extra {
            tensors.push((name, bias));
        }
        serialize(tensors, None).unwrap()
    }

    #[test]
    fn only_linear_audio_weights_are_replaced() {
        let input = fixture(None);
        let mut output = Vec::new();
        let layers = convert(
            &mut input.as_slice(),
            input.len() as u64,
            &mut output,
            |r, c, v| {
                assert_eq!((r, c), (2, 64));
                assert_eq!(v, [17; 256]);
                Ok([vec![1; 128], vec![2; 4], vec![3; 4]])
            },
        )
        .unwrap();
        assert_eq!(layers, BTreeSet::from(["audio_tower.proj1".to_owned()]));
        let source = SafeTensors::deserialize(&input).unwrap();
        let target = SafeTensors::deserialize(&output).unwrap();
        for (key, tensor) in source.iter() {
            if key != "audio_tower.proj1.weight" {
                assert_eq!(target.tensor(key).unwrap(), tensor);
            }
        }
        let weight = target.tensor("audio_tower.proj1.weight").unwrap();
        assert_eq!(weight.dtype(), Dtype::U32);
        assert_eq!(weight.shape(), [2, 16]);
        assert_eq!(
            target.tensor("audio_tower.proj1.scales").unwrap().data(),
            [2; 4]
        );
        assert_eq!(
            target.tensor("audio_tower.proj1.biases").unwrap().data(),
            [3; 4]
        );
    }

    #[test]
    fn explicit_failures_on_truncation_requantization_or_bad_output() {
        for suffix in ["scales", "biases"] {
            let input = fixture(Some(&format!("audio_tower.proj1.{suffix}")));
            assert!(
                convert(
                    &mut input.as_slice(),
                    input.len() as u64,
                    &mut Vec::new(),
                    |_, _, _| unreachable!()
                )
                .is_err()
            );
        }
        let input = fixture(None);
        assert!(header(&mut input.as_slice(), input.len() as u64 + 1).is_err());
        assert!(
            convert(
                &mut input.as_slice(),
                input.len() as u64,
                &mut Vec::new(),
                |_, _, _| Ok(Default::default())
            )
            .is_err()
        );
        assert!(header(&mut u64::MAX.to_le_bytes().as_slice(), u64::MAX).is_err());
    }
}
