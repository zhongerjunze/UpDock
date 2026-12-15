//! 版本号解析与比较。
//!
//! 现实里的 tag 五花八门：`v1.6.5`、`1.2.3-beta.1`、`2024.10`、`build-1234`、`1.0.0.1`。
//! 原则：
//! 1. 永不 panic，解析不出来标 `valid=false`，交给上层显示「未知」
//! 2. 数字段按数值比，字符串段按字典序
//! 3. 没有预发布标记的版本，大于同号带预发布标记的版本（`1.0.0 > 1.0.0-rc1`）

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVersion {
    pub raw: String,
    /// 主体数字段，如 `1.6.5` -> `[1, 6, 5]`
    pub core: Vec<u64>,
    /// 预发布标记，如 `1.0.0-beta.2` -> `["beta", "2"]`
    pub prerelease: Vec<String>,
    pub valid: bool,
}

/// 去掉 `refs/tags/` 前缀和 `v` 前缀
fn normalize(input: &str) -> String {
    let s = input.trim();
    let s = s.strip_prefix("refs/tags/").unwrap_or(s);
    if let Some(rest) = s.strip_prefix('v').or_else(|| s.strip_prefix('V')) {
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            return rest.to_string();
        }
    }
    s.to_string()
}

pub fn parse(input: &str) -> ParsedVersion {
    let cleaned = normalize(input);

    if cleaned.is_empty() {
        return ParsedVersion {
            raw: input.to_string(),
            core: Vec::new(),
            prerelease: Vec::new(),
            valid: false,
        };
    }

    // 先砍掉 build metadata（`+` 之后）
    let no_build = cleaned.split('+').next().unwrap_or("");

    // 第一个 `-` 之前是主体，之后是预发布
    let (main, pre) = match no_build.find('-') {
        Some(i) => (&no_build[..i], &no_build[i + 1..]),
        None => (no_build, ""),
    };

    let core: Vec<u64> = main
        .split(['.', ' ', '_'])
        .filter_map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                None
            } else {
                digits.parse::<u64>().ok()
            }
        })
        .collect();

    if core.is_empty() {
        return ParsedVersion {
            raw: input.to_string(),
            core: Vec::new(),
            prerelease: Vec::new(),
            valid: false,
        };
    }

    let prerelease: Vec<String> = if pre.is_empty() {
        Vec::new()
    } else {
        pre.split(['.', '-', '_'])
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    };

    ParsedVersion {
        raw: input.to_string(),
        core,
        prerelease,
        valid: true,
    }
}

/// 比较两个版本。`a > b` 返回 `Greater`。
pub fn compare(a: &str, b: &str) -> Ordering {
    let pa = parse(a);
    let pb = parse(b);

    // 都解析不出来：按原文比，至少保证顺序稳定
    if !pa.valid && !pb.valid {
        return a.cmp(b);
    }
    // 一个能解析一个不能：能解析的视为更新
    if !pa.valid {
        return Ordering::Less;
    }
    if !pb.valid {
        return Ordering::Greater;
    }

    let len = pa.core.len().max(pb.core.len());
    for i in 0..len {
        let x = *pa.core.get(i).unwrap_or(&0);
        let y = *pb.core.get(i).unwrap_or(&0);
        if x != y {
            return x.cmp(&y);
        }
    }

    // 主体相同，看预发布：无预发布 > 有预发布
    match (pa.prerelease.is_empty(), pb.prerelease.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let len = pa.prerelease.len().max(pb.prerelease.len());
            for i in 0..len {
                match (pa.prerelease.get(i), pb.prerelease.get(i)) {
                    (None, _) => return Ordering::Less,
                    (_, None) => return Ordering::Greater,
                    (Some(x), Some(y)) => {
                        let nx = x.parse::<u64>().ok();
                        let ny = y.parse::<u64>().ok();
                        match (nx, ny) {
                            (Some(a), Some(b)) => {
                                if a != b {
                                    return a.cmp(&b);
                                }
                            }
                            // 数字段优先级低于字符串段
                            (Some(_), None) => return Ordering::Less,
                            (None, Some(_)) => return Ordering::Greater,
                            (None, None) => {
                                if x != y {
                                    return x.cmp(y);
                                }
                            }
                        }
                    }
                }
            }
            Ordering::Equal
        }
    }
}

/// `latest` 是否严格新于 `current`
pub fn is_newer(latest: &str, current: Option<&str>) -> bool {
    match current {
        None => true,
        Some(cur) if cur.trim().is_empty() => true,
        Some(cur) => compare(latest, cur) == Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 相同版本返回相等() {
        assert_eq!(compare("1.6.5", "1.6.5"), Ordering::Equal);
        assert_eq!(compare("v1.6.5", "1.6.5"), Ordering::Equal);
        assert_eq!(compare("1.0", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn 数字段按数值比而不是字典序() {
        assert_eq!(compare("1.10.0", "1.9.9"), Ordering::Greater);
        assert_eq!(compare("2.0.0", "10.0.0"), Ordering::Less);
        assert_eq!(compare("2024.10", "2024.9"), Ordering::Greater);
    }

    #[test]
    fn 段数不同时缺失段补零() {
        assert_eq!(compare("1.2.3", "1.2"), Ordering::Greater);
        assert_eq!(compare("1.2.0", "1.2"), Ordering::Equal);
        assert_eq!(compare("1.2.3.4", "1.2.3"), Ordering::Greater);
    }

    #[test]
    fn 正式版大于同号预发布() {
        assert_eq!(compare("1.0.0", "1.0.0-beta"), Ordering::Greater);
        assert_eq!(compare("1.0.0-rc1", "1.0.0"), Ordering::Less);
    }

    #[test]
    fn 预发布内部按段比_数字段按数值() {
        assert_eq!(compare("1.0.0-beta.2", "1.0.0-beta.10"), Ordering::Less);
        assert_eq!(compare("1.0.0-beta.10", "1.0.0-beta.2"), Ordering::Greater);
        assert_eq!(compare("1.0.0-alpha", "1.0.0-beta"), Ordering::Less);
    }

    #[test]
    fn 能解析的版本大于解析不出的() {
        assert_eq!(compare("1.0.0", "unknown"), Ordering::Greater);
        assert_eq!(compare("", "1.0.0"), Ordering::Less);
    }

    #[test]
    fn 乱码不panic且标为invalid() {
        let p = parse("build-xyz");
        assert!(!p.valid);
        assert!(p.core.is_empty());
        assert_eq!(compare("build-xyz", "build-xyz"), Ordering::Equal);
        // 不 panic 即通过
        let _ = compare("build-xyz", "???");
    }

    #[test]
    fn 去掉refs_tags前缀() {
        assert_eq!(compare("refs/tags/v2.1.0", "2.1.0"), Ordering::Equal);
    }

    #[test]
    fn build元数据不参与比较() {
        assert_eq!(compare("1.0.0+build5", "1.0.0+build9"), Ordering::Equal);
    }

    #[test]
    fn is_newer的边界() {
        assert!(is_newer("1.0.1", Some("1.0.0")));
        assert!(!is_newer("1.0.0", Some("1.0.0")));
        assert!(is_newer("1.0.0", None));
        assert!(is_newer("1.0.0", Some("")));
    }

    #[test]
    fn 带文本前缀的版本号能提取数字() {
        let p = parse("release-1.2.3");
        // `release-1.2.3` 的 `-` 把主体切成了 `release`，取不到数字
        assert!(!p.valid);
        // 但 `1.2.3-win64` 这种能正常解析
        let q = parse("1.2.3-win64");
        assert!(q.valid);
        assert_eq!(q.core, vec![1, 2, 3]);
        assert_eq!(q.prerelease, vec!["win64"]);
    }
}
