//! Short number formats used everywhere in the UI.

pub fn tokens(n: u64) -> String {
    let f = n as f64;
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => trim(f / 1e3, "K"),
        1_000_000..=999_999_999 => trim(f / 1e6, "M"),
        _ => trim(f / 1e9, "B"),
    }
}

fn trim(v: f64, unit: &str) -> String {
    if v >= 100.0 {
        format!("{v:.0}{unit}")
    } else if v >= 10.0 {
        format!("{v:.1}{unit}")
    } else {
        format!("{v:.2}{unit}")
    }
}

pub fn cost(v: f64) -> String {
    if v <= 0.0 {
        "$0".to_string()
    } else if v < 0.01 {
        "<$0.01".to_string()
    } else if v < 1000.0 {
        format!("${v:.2}")
    } else {
        format!("${}", group(v.round() as u64))
    }
}

pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn bytes(n: u64) -> String {
    let f = n as f64;
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.0} KB", f / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MB", f / 1048576.0)
    } else {
        format!("{:.2} GB", f / 1073741824.0)
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", group(n as u64), if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(tokens(940), "940");
        assert_eq!(tokens(48_230_000), "48.2M");
        assert_eq!(tokens(1_234_000_000), "1.23B");
        assert_eq!(cost(182.4), "$182.40");
        assert_eq!(cost(12_345.6), "$12,346");
        assert_eq!(cost(0.004), "<$0.01");
        assert_eq!(bytes(1_500_000), "1.4 MB");
        assert_eq!(plural(1, "session", "sessions"), "1 session");
    }
}
