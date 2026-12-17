//! The sealing bucket: what a view shows of an amount it may not disclose.

/// Power-of-two magnitude bucket for sealed-amount display: the smallest
/// power of two at or above `x` (0 for non-positive input).
pub fn pow2_bucket(x: f64) -> f64 {
    if !x.is_finite() || x <= 0.0 {
        return 0.0;
    }
    let e = libm::ceil(libm::log2(x));
    libm::exp2(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        assert_eq!(pow2_bucket(0.0), 0.0);
        assert_eq!(pow2_bucket(1.0), 1.0);
        assert_eq!(pow2_bucket(3.0), 4.0);
        assert_eq!(pow2_bucket(4.0), 4.0);
        assert_eq!(pow2_bucket(700.0), 1024.0);
        assert_eq!(pow2_bucket(f64::NAN), 0.0);
    }
}
