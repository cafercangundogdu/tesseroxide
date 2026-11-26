//! Lightweight tests that need no external data (they run on every `cargo test`).
//! The golden values were produced from the Tesseract 5.5.3 C++ source (helpers.h TRand, functions.h Tanh/Logistic)
//! with a small program compiled against it.

use tesseroxide::act::{self, TRand};
use tesseroxide::reader::Reader;

#[test]
fn trand_array_matches_tesseract() {
    let mut r = TRand::new(0);
    let got: Vec<i32> = (0..5).map(|_| r.int_rand()).collect();
    assert_eq!(
        got,
        [167951807, 218396424, 1299921937, 861605236, 823830125]
    );
    // SignedRand(double): the C++ output with %.17g
    assert_eq!(r.signed_rand(0.5), 0.060_859_633_405_161_87);
    assert_eq!(r.signed_rand(1.0), -0.841_779_299_006_694_6);
}

#[test]
#[allow(clippy::approx_constant)] // 3.14159 is a deliberate input: the expected bits come from the C++ measurement
fn tanh_logistic_golden_bits() {
    // (x, Tanh(x) bits, Logistic(x) bits) — Tesseract functions.h
    let gold: [(f32, u32, u32); 12] = [
        (0.0, 0x00000000, 0x3f000000),
        (0.001, 0x3a831243, 0x3f001062),
        (0.37, 0x3eb53e47, 0x3f1769da),
        (-0.37, 0xbeb53e47, 0x3ed12c4c),
        (1.5, 0x3f67b7cc, 0x3f514c90),
        (-2.25, 0xbf7a5feb, 0x3dc34698),
        (7.9, 0x3f7ffffb, 0x3f7fe7b7),
        (15.99, 0x3f800000, 0x3f7ffffe),
        (16.0, 0x3f800000, 0x3f800000),
        (100.0, 0x3f800000, 0x3f800000),
        (-1e-7, 0xb3d6bf4e, 0x3f000000),
        (3.14159, 0x3f7f0baf, 0x3f75653c),
    ];
    for (x, t, l) in gold {
        assert_eq!(act::tanh(x).to_bits(), t, "Tanh({x})");
        assert_eq!(act::logistic(x).to_bits(), l, "Logistic({x})");
    }
}

#[test]
fn tanh_logistic_properties() {
    let mut prev = -1.0f32;
    let mut x = -20.0f32;
    while x < 20.0 {
        let t = act::tanh(x);
        assert_eq!(
            t.to_bits(),
            (-act::tanh(-x)).to_bits(),
            "tanh must be an odd function: {x}"
        );
        assert!(t >= prev, "tanh must be monotonic: {x}");
        assert!((-1.0..=1.0).contains(&t));
        let l = act::logistic(x);
        assert!((0.0..=1.0).contains(&l));
        if x < 0.0 {
            // C++: 1 - Logistic(-x)
            assert_eq!(l.to_bits(), (1.0 - act::logistic(-x)).to_bits());
        }
        prev = t;
        x += 0.0137;
    }
}

#[test]
fn vector_activation_matches_scalar() {
    // tanh_slice / logistic_slice (including the SIMD paths) must be bit-exact with the scalar version.
    let v0: Vec<f32> = (0..4099)
        .map(|i| ((i * 7919) % 4000) as f32 / 100.0 - 20.0)
        .collect();
    let mut t = v0.clone();
    act::tanh_slice(&mut t);
    let mut l = v0.clone();
    act::logistic_slice(&mut l);
    for (i, &x) in v0.iter().enumerate() {
        assert_eq!(
            t[i].to_bits(),
            act::tanh(x).to_bits(),
            "tanh_slice[{i}] x={x}"
        );
        assert_eq!(
            l[i].to_bits(),
            act::logistic(x).to_bits(),
            "logistic_slice[{i}] x={x}"
        );
    }
}

#[test]
fn quantize_and_rounding() {
    // helpers.h IntCastRounded: round away from zero
    assert_eq!(act::round_f32(0.5), 1);
    assert_eq!(act::round_f32(-0.5), -1);
    assert_eq!(act::round_f32(1.49), 1);
    assert_eq!(act::round_f32(-2.5), -3);
    assert_eq!(act::round_f64(2.5), 3);
    assert_eq!(act::round_f64(-0.4999), 0);
    // NetworkIO int mode: x*127 is rounded, clamped to [-127, 127]
    assert_eq!(act::quantize(1.0), 127);
    assert_eq!(act::quantize(-1.0), -127);
    assert_eq!(act::quantize(5.0), 127);
    assert_eq!(act::quantize(-5.0), -127);
    assert_eq!(act::quantize(0.0), 0);
    assert_eq!(act::quantize(0.5 / 127.0), 1);
    let src: Vec<f32> = (-300..=300).map(|i| i as f32 / 200.0).collect();
    let mut dst = vec![0i8; src.len()];
    act::quantize_slice(&src, &mut dst);
    for (s, d) in src.iter().zip(&dst) {
        assert_eq!(*d, act::quantize(*s), "quantize_slice({s})");
    }
}

#[test]
fn softmax_properties() {
    let mut v = vec![1.0f32, 2.0, 3.0, -100.0, 0.5];
    act::softmax_inplace(&mut v);
    let s: f32 = v.iter().sum();
    assert!((s - 1.0).abs() < 1e-6);
    assert!(v[2] > v[1] && v[1] > v[0] && v[3] >= 0.0);
    let mut e: Vec<f32> = vec![];
    act::softmax_inplace(&mut e);
    let mut one = vec![42.0f32];
    act::softmax_inplace(&mut one);
    assert_eq!(one, [1.0]);
}

#[test]
fn reader_little_endian_and_string() {
    let mut b = vec![];
    b.extend_from_slice(&(-5i32).to_le_bytes());
    b.extend_from_slice(&1.5f32.to_le_bytes());
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(b"abc");
    b.push(0x80);
    b.extend_from_slice(&7i64.to_le_bytes());
    b.extend_from_slice(&2.25f64.to_le_bytes());
    let mut r = Reader::new(&b);
    assert_eq!(r.i32().unwrap(), -5);
    assert_eq!(r.f32().unwrap(), 1.5);
    assert_eq!(r.string().unwrap(), "abc");
    assert_eq!(r.i8().unwrap(), -128);
    assert_eq!(r.i64().unwrap(), 7);
    assert_eq!(r.f64().unwrap(), 2.25);
    assert_eq!(r.pos, b.len());
    assert!(r.u8().is_err(), "EOF must error");
    // error if the length prefix overflows
    let bad = 100u32.to_le_bytes();
    assert!(Reader::new(&bad).string().is_err());
}

#[test]
fn model_load_error_no_panic() {
    assert!(tesseroxide::model::Model::load("/nonexistent/dir/model.traineddata").is_err());
    let dir = std::env::temp_dir().join(format!("tesseroxide_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("corrupt.traineddata");
    std::fs::write(&p, b"this is not a traineddata").unwrap();
    assert!(tesseroxide::model::Model::load(p.to_str().unwrap()).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

/// Fuzz minimizations (ref/qa/fuzz-crashes/min, tests/data/fuzz): the same calls as the fuzz targets must finish
/// without panic, huge allocation or exponential time (F1/F2 dawg, F3 PNG, F5 unicharset encoding).
#[test]
fn fuzz_minimizations_regression() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fuzz");
    let rd = |n: &str| std::fs::read(dir.join(n)).unwrap();
    for n in ["dawg-1.bin", "dawg-2.bin"] {
        let d = rd(n);
        assert!(
            tesseroxide::dict::SquishedDawg::load(&d[5..], tesseroxide::dict::DawgType::Word, 1)
                .is_err(),
            "{n}"
        );
    }
    for n in ["png-3.bin", "png-4.bin"] {
        assert!(tesseroxide::Pix::decode_png(&rd(n)).is_err(), "{n}");
    }
    for n in ["unicharset-6.bin", "unicharset-7.bin", "unicharset-8.bin"] {
        let data = rd(n);
        let t = std::time::Instant::now();
        let _ = tesseroxide::model::Unicharset::parse(&String::from_utf8_lossy(&data));
        if let Ok(us) = tesseroxide::unichar::UnicharsetExt::parse(&data) {
            let tail = data.rsplit(|&b| b == b'\n').next().unwrap_or(&[]);
            let _ = us.encode_word(tail);
            let _ = us.encode_string(tail);
            let _ = us.encode_string_lossy(tail);
            let _ = us.step(tail);
        }
        assert!(t.elapsed().as_secs() < 20, "{n}: {:?}", t.elapsed());
    }
}
