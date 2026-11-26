//! Bit-exact equivalents of C/C++ number formatting: `printf("%g")`, `std::ostream << double`
//! (default floating-point field, `precision(n)`), `std::to_string(float)` (`%f`).
//! Rust's `{:.N}` / `{:.Ne}` formats use the same rounding as C (exact binary value, ties-to-even)
//! so only layout differences are adapted.

/// C++ single expression `a * b + c`, with the rounding of the Tesseract build on this architecture
/// (on aarch64 and x86-64-v3 `fmadd` via fp-contract; see [`crate::act::fma_contract`]).
#[inline]
pub fn fma32(a: f32, b: f32, c: f32) -> f32 {
    if crate::act::fma_contract() {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// Double version of [`fma32`].
#[inline]
pub fn fma64(a: f64, b: f64, c: f64) -> f64 {
    if crate::act::fma_contract() {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// `printf("%.{prec}g", x)` (and `ostream.precision(prec) << x`).
pub fn g(x: f64, prec: usize) -> String {
    let prec = prec.max(1);
    if x.is_nan() {
        return if x.is_sign_negative() {
            "-nan".into()
        } else {
            "nan".into()
        };
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf".into() } else { "inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let e = format!("{:.*e}", prec - 1, x);
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if exp < -4 || exp >= prec as i32 {
        let m = strip_zeros(mant);
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    } else {
        let f = format!("{:.*}", (prec as i32 - 1 - exp) as usize, x);
        strip_zeros(&f).to_string()
    }
}

fn strip_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// `std::to_string(float/double)` = `%f`.
pub fn f6(x: f64) -> String {
    format!("{x:.6}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g_matches_c() {
        // Compared against C (macOS libc) output
        let cases: &[(f64, &str)] = &[
            (0.125, "0.125"),
            (2.5, "2.5"),
            (1e-5, "1e-05"),
            (123456789.0, "1.2345679e+08"),
            (0.0001, "0.0001"),
            (1e21, "1e+21"),
            (-0.0, "-0"),
            (100.0, "100"),
            (12345.678, "12345.678"),
            (0.00012345678, "0.00012345678"),
            (1.0 / 3.0, "0.33333333"),
        ];
        for &(x, want) in cases {
            assert_eq!(g(x, 8), want, "{x}");
        }
        assert_eq!(g(0.96, 4), "0.96");
        assert_eq!(g(0.9612345, 4), "0.9612");
        assert_eq!(f6(95.0), "95.000000");
    }
}
