use super::*;

const D: usize = 32;

fn layer() -> Layer {
    let p = Projection::synthetic;
    let n = Norm::synthetic;
    Layer {
        input: n(D),
        q: p(D, WIDTH, 1),
        q_norm: n(HEAD),
        k: p(D, KV, 2),
        k_norm: n(HEAD),
        v: p(D, KV, 3),
        out: p(WIDTH, D, 4),
        post: n(D),
        up: p(D, 3 * D, 5),
        gate: p(D, 3 * D, 6),
        down: p(3 * D, D, 7),
    }
}

fn same(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert!(x.is_finite());
        assert_eq!(x.to_bits(), y.to_bits(), "component {i}");
    }
}

#[test]
fn all_rewinds_match_serial_kv_and_the_next_actual_token_bitwise() {
    let layer = layer();
    let past = 253;
    let history: Vec<_> = (0..past * KV)
        .map(|i| ((i * 31) % 97) as f32 / 51. - 1.)
        .collect();
    let cache = || Cache {
        keys: history.clone(),
        values: history.iter().rev().copied().collect(),
    };
    let input: Vec<_> = (0..(BLOCK + 1) * D)
        .map(|i| ((i * 73) % 101) as f32 / 50. - 1.)
        .collect();
    let angles: Vec<_> = (past * HEAD / 2..(past + BLOCK + 1) * HEAD / 2)
        .map(|i| (i as f32 * 0.041).sin_cos())
        .collect();
    let mut want = input.clone();
    let mut reference = cache();
    for (x, a) in want
        .as_chunks_mut::<D>()
        .0
        .iter_mut()
        .zip(angles.as_chunks::<{ HEAD / 2 }>().0)
    {
        layer.apply(x, a, &mut reference).unwrap();
    }
    for rows in 2..=BLOCK {
        for used in 1..=rows {
            let mut actual = cache();
            let mut x = input[..rows * D].to_vec();
            // The rejected token is the next input after the matching rows.
            x[used * D..].fill(-33.);
            layer
                .apply(&mut x, &angles[..rows * HEAD / 2], &mut actual)
                .unwrap();
            let mut offset = past + rows;
            rewind(std::slice::from_mut(&mut actual), &mut offset, rows - used);
            assert_eq!(offset, past + used);
            same(&x[..used * D], &want[..used * D]);
            same(&actual.keys, &reference.keys[..offset * KV]);
            same(&actual.values, &reference.values[..offset * KV]);
            let mut next = input[used * D..(used + 1) * D].to_vec();
            layer
                .apply(
                    &mut next,
                    &angles[used * HEAD / 2..(used + 1) * HEAD / 2],
                    &mut actual,
                )
                .unwrap();
            same(&next, &want[used * D..(used + 1) * D]);
            same(&actual.keys, &reference.keys[..(offset + 1) * KV]);
            same(&actual.values, &reference.values[..(offset + 1) * KV]);
        }
    }
}

// Uniform attention copies the sign of the current audio to the first
// coordinate of the prompt's final row. Positive and negative chains then
// produce distinct raw tokens and stops. Each embedding overlaps its
// successor in one coordinate, whose magnitude grows by a factor of three.
#[test]
fn edited_audio_unrelated_drafts_and_stops_follow_current_greedy_predictions() {
    let positive = [11528, 16134, ASR_TEXT, 44, 45, 46, 47, 48, 49, IM_END];
    let negative = [51, 52, 53, 54, END_OF_TEXT];
    let mut entries = vec![];
    for (ids, sign) in [(positive.as_slice(), 1.), (negative.as_slice(), -1.)] {
        for (i, &token) in ids.iter().enumerate() {
            let v = sign * 3f32.powi(i as i32);
            entries.extend([(token, i, v), (token, i + 1, v)]);
        }
    }
    let mut acoustic = layer();
    acoustic.q = Projection::sparse(D, WIDTH, &[]);
    acoustic.v = Projection::sparse(D, KV, &[(0, 0, 1.)]);
    acoustic.out = Projection::sparse(WIDTH, D, &[(0, 0, 1.)]);
    acoustic.down = Projection::sparse(3 * D, D, &[]);
    let decoder = Decoder {
        dim: D,
        embed: Projection::sparse(D, VOCAB, &entries),
        layers: vec![acoustic],
        norm: Norm::synthetic(D),
    };
    let mut first = [0.; D];
    first[0] = 1.;
    let mut edit = [0.; 2 * D];
    edit[0] = -1.;
    let previous = decoder.generate(&first, None, 32, &[]).unwrap();
    let edited = decoder.generate(&edit, None, 32, &[]).unwrap();
    assert_eq!(previous, positive);
    assert_eq!(edited, negative);
    assert_eq!(
        decoder.generate(&edit, None, 32, &previous[..9]).unwrap(),
        edited
    );
    for (lang, expected) in [(None, &positive[..]), (Some("Korean"), &positive[3..])] {
        let serial = decoder.generate(&first, lang, 32, &[]).unwrap();
        assert_eq!(serial, expected);
        assert_eq!(transcript(&serial, lang.is_none()), &positive[3..]);
        for matched in 0..serial.len() {
            let mut prior = serial[..matched].to_vec();
            prior.extend([65, 66, 67, 68, 69]);
            let actual = decoder.generate(&first, lang, 32, &prior).unwrap();
            assert_eq!(actual, serial, "shared prefix of {matched}");
        }
        let n = serial.len();
        assert_eq!(
            decoder.generate(&first, lang, n, &serial[..n - 1]).unwrap(),
            serial
        );
        assert!(
            decoder
                .generate(&first, lang, n - 1, &serial[..n - 1])
                .is_err()
        );
    }
    assert_eq!(greedy(&[-2., 1., 1.], false).unwrap(), 1);
    assert!(greedy(&[0., f32::NAN], false).is_err());
}

#[test]
fn only_the_auto_language_name_uses_the_two_language_scores() {
    let [en, ko] = BILINGUAL;
    let mut logits = vec![-10.; VOCAB];
    logits[8453] = 5.;
    for (i, preferred) in [ko, en].into_iter().enumerate() {
        logits[preferred] = i as f32;
        assert_eq!(greedy(&logits, true).unwrap(), preferred);
        assert_eq!(greedy(&logits, false).unwrap(), 8453);
    }
    logits[2240] = 6.;
    assert_eq!(greedy(&logits, true).unwrap(), 2240);
    let short = [LANGUAGE, 2240, IM_END];
    assert!(transcript(&short, true).is_empty());
    assert_eq!(transcript(&short, false), short);
}
