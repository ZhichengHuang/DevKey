//! Optional, immutable statements from the requester. They never select
//! resources, authorize operations, or enforce billing limits.
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

pub(super) fn single_line(reason: &str) -> bool {
    !reason.chars().any(|c| c.is_control()
            || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Usd(u64);

impl TryFrom<f64> for Usd {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        let cents = (value * 100.).round() as u64;
        if !(0.0..=1_000_000.0).contains(&value) || cents as f64 / 100. != value {
            return Err("expected USD in whole cents");
        }
        Ok(Self(cents))
    }
}

impl From<Usd> for f64 {
    fn from(usd: Usd) -> Self {
        usd.0 as f64 / 100.
    }
}

impl std::fmt::Display for Usd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0 % 100)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spend {
    pub limit_usd: Usd,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimate_usd: Option<Usd>,
    #[serde(default)]
    pub services: Vec<String>,
}

impl Spend {
    fn valid(&self) -> bool {
        self.estimate_usd
            .as_ref()
            .is_none_or(|v| v.0 <= self.limit_usd.0)
            && self.services.len() <= 20
            && self.services.iter().enumerate().all(|(i, name)| {
                (1..=41).contains(&name.len())
                    && !name.starts_with('-')
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && !self.services[..i].contains(name)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spend: Option<Spend>,
}

impl Details {
    pub fn valid(&self) -> bool {
        (self.title.is_some() || self.spend.is_some())
            && self.title.as_ref().is_none_or(|title| {
                !title.is_empty()
                    && title.trim() == title
                    && title.chars().count() <= 80
                    && single_line(title)
            })
            && self.spend.as_ref().is_none_or(Spend::valid)
    }

    // Bind the exact title, amounts in integer cents and ordered ASCII
    // service names. An absent estimate is distinct from zero.
    pub fn canonical(&self) -> String {
        let title = B64.encode(self.title.as_deref().unwrap_or_default());
        match &self.spend {
            None => format!("{title}\n-"),
            Some(s) => format!(
                "{title}\n{}\n{}\n{}",
                s.limit_usd.0,
                s.estimate_usd
                    .as_ref()
                    .map_or_else(|| "-".into(), |v| v.0.to_string()),
                s.services.join(",")
            ),
        }
    }

    pub fn display(&self) -> String {
        let mut lines = vec!["申请方声明".to_string()];
        if let Some(title) = &self.title {
            lines.push(format!("任务 · {title}"));
        }
        if let Some(s) = &self.spend {
            lines.push(format!("申报最高费用 · USD {}（不强制限额）", s.limit_usd));
            if let Some(estimate) = &s.estimate_usd {
                lines.push(format!("预计费用 · USD {estimate}"));
            }
            if !s.services.is_empty() {
                lines.push(format!("申报服务 · {}", s.services.join("、")));
            }
        } else {
            lines.push("未申报费用".to_owned());
        }
        lines.join("\n")
    }
}
