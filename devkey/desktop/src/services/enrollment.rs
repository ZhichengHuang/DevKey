//! Review both public keys locally. The helper independently validates the
//! configuration, revoked devices, network recovery and service state on write.
use super::{Output, Result, helper};
use base64::{Engine, engine::general_purpose::STANDARD};
use p256::ecdsa::VerifyingKey;
use std::process::Command;

#[derive(Clone, PartialEq)]
pub(crate) struct ReviewedPhone {
    target: Target,
    keys: String,
    fingerprint: String,
}

#[derive(Clone, PartialEq)]
enum Target {
    New(String),
    Replacement(String),
}

const BAD_PAIR: &str = "请从 iPhone 重新复制两把不同的配对公钥，并完整粘贴。";
const UNCERTAIN: &str = "未能确认写入结果。请先检查本机配置和手机指纹，暂勿重试或启用服务。";

impl ReviewedPhone {
    pub fn review(project: &str, pair: &str, old: Option<&str>) -> Result<Self> {
        let project = project.trim();
        let target = match old {
            Some(id) if !id.is_empty() => Target::Replacement(id.into()),
            Some(_) => return Err("请先点击「核对手机」".into()),
            None => {
                if !(1..=90).contains(&project.len())
                    || !project
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                {
                    return Err("请填写 1 至 90 位项目名，仅限英文字母、数字或 . _ -".into());
                }
                Target::New(project.into())
            }
        };
        let keys = pair.trim();
        // Two base64-encoded uncompressed 65-byte SEC1 points and one separator.
        if keys.len() != 177 {
            return Err(BAD_PAIR.into());
        }
        let (reader, approver) = keys.split_once('.').ok_or(BAD_PAIR)?;
        let (_, fingerprint) =
            devkey_protocol::phone_keys(reader, approver).map_err(|_| BAD_PAIR)?;
        for key in [reader, approver] {
            let bytes = STANDARD.decode(key).map_err(|_| BAD_PAIR)?;
            VerifyingKey::from_sec1_bytes(&bytes).map_err(|_| BAD_PAIR)?;
        }
        if old == Some(&fingerprint) {
            return Err("新旧手机指纹相同。请核对新手机上的公钥。".into());
        }
        Ok(Self {
            target,
            keys: keys.into(),
            fingerprint,
        })
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn description(&self) -> String {
        match &self.target {
            Target::New(project) => format!("首次配对 · 项目 {project}"),
            Target::Replacement(old) => format!("换机沿用原项目 · 旧手机 {old}"),
        }
    }

    pub fn replacing(&self) -> bool {
        matches!(self.target, Target::Replacement(_))
    }

    pub fn matches(&self, project: &str, keys: &str, old: Option<&str>) -> bool {
        self.keys == keys.trim()
            && match (&self.target, old) {
                (Target::New(name), None) => name == project.trim(),
                (Target::Replacement(id), Some(old)) => id == old,
                _ => false,
            }
    }

    pub fn apply(self) -> Result<Output> {
        self.run(Command::new(helper()?))
    }

    pub(super) fn run(self, mut command: Command) -> Result<Output> {
        let args = match &self.target {
            Target::New(project) => ["init", project, &self.keys],
            Target::Replacement(old) => ["replace-phone", old, &self.keys],
        };
        let output = command
            .args(args)
            .output()
            .map_err(|_| "无法运行包内辅助程序")?;
        self.receipt(output.status.success(), &output.stdout, &output.stderr)
    }

    fn receipt(&self, success: bool, stdout: &[u8], stderr: &[u8]) -> Result<Output> {
        if !success {
            return Err(if self.replacing() {
                "换机失败。请确认已撤销旧手机、恢复网络并注销后台服务，且两把公钥都是新的。"
            } else {
                "初始化失败。请检查项目名、公钥和配置目录，已有配置不会被覆盖。"
            }
            .into());
        }
        let line = std::str::from_utf8(stdout)
            .ok()
            .filter(|_| stderr.is_empty())
            .and_then(|v| v.strip_suffix('\n'))
            .ok_or(UNCERTAIN)?;
        if self.replacing() {
            if line != self.fingerprint {
                return Err(UNCERTAIN.into());
            }
            Ok(Output::Phone(
                self.fingerprint.clone(),
                "预览已换机。请启用服务，再点「核对手机」确认新指纹后配对。".into(),
            ))
        } else {
            let id = line.strip_prefix("Mac ID: ").ok_or(UNCERTAIN)?;
            let mac = uuid::Uuid::parse_str(id).map_err(|_| UNCERTAIN)?;
            if mac.to_string() != id
                || mac.get_version_num() != 4
                || mac.get_variant() != uuid::Variant::RFC4122
            {
                return Err(UNCERTAIN.into());
            }
            Ok(Output::Message(
                "预览已初始化。请启用服务，再点「核对手机」确认指纹后配对。".into(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::prelude::*;
    use std::time::Duration;

    // Cross-checked with the standalone phone-id command, in each role order.
    const ID: &str = "df1f571b-87feb2d0-fd444d1c-52c705de";
    const SWAPPED: &str = "237c30e4-a5bcc1e5-0dc33ef0-dfe33c87";
    const OLD: &str = "10000000-20000000-30000000-40000000";

    fn key(i: u8) -> String {
        let k = p256::ecdsa::SigningKey::from_slice(&[i; 32]).unwrap();
        STANDARD.encode(k.verifying_key().to_encoded_point(false))
    }

    #[test]
    fn enrollment_binds_project_role_order_and_replacement() {
        let keys = format!("{}.{}", key(1), key(2));
        let other = format!("{}.{}", key(2), key(1));
        let init = ReviewedPhone::review(" demo ", &format!("{keys}\n"), None).unwrap();
        assert_eq!(init.fingerprint(), ID);
        assert!(init.matches("demo", &keys, None));
        assert!(!init.matches("other", &keys, None));
        assert!(!init.matches("demo", &other, None));
        assert!(!init.matches("demo", &keys, Some(OLD)));
        assert_eq!(
            ReviewedPhone::review("demo", &other, None)
                .unwrap()
                .fingerprint(),
            SWAPPED
        );
        for name in ["", "a b", "a/b", "无", &"a".repeat(91)] {
            assert!(ReviewedPhone::review(name, &keys, None).is_err());
        }
        assert!(ReviewedPhone::review("", &keys, Some(ID)).is_err());
        let replacement = ReviewedPhone::review("", &keys, Some(OLD)).unwrap();
        assert!(replacement.matches("", &keys, Some(OLD)));
        assert!(!replacement.matches("", &keys, Some(SWAPPED)));
        assert!(!replacement.matches("demo", &keys, None));
        let mut invalid = [0u8; 65];
        invalid[0] = 4;
        for pair in [
            format!("{0}.{0}", key(1)),
            format!("{}.{}", key(1), STANDARD.encode(invalid)),
            format!("{keys}."),
            format!("{}!", &keys[..176]),
            "x".repeat(10000),
        ] {
            assert_eq!(
                ReviewedPhone::review("demo", &pair, None).err().as_deref(),
                Some(BAD_PAIR)
            );
        }
    }

    #[test]
    fn enrollment_rejects_unexpected_helper_receipts() {
        let pair = format!("{}.{}", key(1), key(2));
        let mac = b"Mac ID: 4a411cf2-d1ab-409d-a173-72cf9fc09afb\n";
        let id = format!("{ID}\n");
        let init = ReviewedPhone::review("demo", &pair, None).unwrap();
        let replacement = ReviewedPhone::review("", &pair, Some(OLD)).unwrap();
        assert!(matches!(
            init.receipt(true, mac, b""),
            Ok(Output::Message(_))
        ));
        assert!(
            matches!(replacement.receipt(true,id.as_bytes(),b""),Ok(Output::Phone(v,_)) if v == ID)
        );
        for (candidate, expected, wrong) in [
            (&init, mac.as_slice(), id.as_bytes()),
            (&replacement, id.as_bytes(), mac.as_slice()),
        ] {
            assert!(candidate.receipt(false, expected, b"").is_err());
            assert!(candidate.receipt(true, expected, b"warning").is_err());
            for bad in [
                wrong,
                b"Mac ID: 00000000-0000-0000-0000-000000000000\n",
                format!("{SWAPPED}\n").as_bytes(),
                &[expected, b"extra\n"].concat(),
                b"\xff",
                pair.as_bytes(),
            ] {
                assert_eq!(
                    candidate.receipt(true, bad, b"").err().as_deref(),
                    Some(UNCERTAIN)
                );
            }
        }
    }

    const KEYS: &str = "text:在此粘贴 iPhone 复制的两把公钥";
    const INIT: &str = "指纹一致，初始化预览";
    const CHECK: &str = "核对首次配对指纹";
    const CANCEL: &str = "取消核对并清空公钥";
    const PROJECT: &str = "text:项目名 · 英文字母、数字或 . _ -";
    const SECOND: Duration = Duration::from_secs(1);

    fn paste(h: &mut nsh_testing::Headless) {
        h.paste(
            KEYS,
            &nsh_core::PasteEvent::new(format!("{}.{}", key(1), key(2))),
        )
        .unwrap();
    }

    #[test]
    fn enrollment_requires_visible_current_review_before_initialization() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<crate::App>(),
        ))
        .unwrap();
        h.wait_for("接入设置").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for(CHECK).unwrap();
        h.type_text(PROJECT, "demo").unwrap();
        h.press(CHECK).unwrap();
        h.wait_for(BAD_PAIR).unwrap();
        paste(&mut h);
        h.wait_for_gone(INIT, SECOND).unwrap();
        h.press(CHECK).unwrap();
        h.wait_for(ID).unwrap();
        h.wait_for("首次配对 · 项目 demo").unwrap();
        h.wait_for(INIT).unwrap();
        h.type_text("text:demo", "2").unwrap();
        h.wait_for_gone(INIT, SECOND).unwrap();
        h.wait_for_gone(ID, SECOND).unwrap();
        h.press(CHECK).unwrap();
        h.wait_for("首次配对 · 项目 demo2").unwrap();
        h.press(CANCEL).unwrap();
        h.wait_for_gone(INIT, SECOND).unwrap();
        h.press(CHECK).unwrap();
        h.wait_for(BAD_PAIR).unwrap();
        paste(&mut h);
        h.press(CHECK).unwrap();
        h.wait_for(INIT).unwrap();
        h.press("切到系统服务").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for_gone(CHECK, SECOND).unwrap();
        h.press("切到预览").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for(CHECK).unwrap();
        h.wait_for_gone(INIT, SECOND).unwrap();
        h.wait_for_gone(ID, SECOND).unwrap();
    }

    #[component]
    fn Replace() -> impl IntoElement {
        crate::setup::settings(
            signal(false),
            signal(false),
            crate::reminders::Reminders::new(),
            crate::awake::Control::new(),
            crate::lock_hint::Control::new(),
            signal(OLD.to_owned()),
        )
    }

    #[test]
    fn enrollment_replacement_forgets_confirmation_on_key_edit() {
        let mut h =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Replace,
            >()))
            .unwrap();
        h.wait_for("核对换机指纹").unwrap();
        paste(&mut h);
        h.press("核对换机指纹").unwrap();
        h.wait_for(&format!("换机沿用原项目 · 旧手机 {OLD}"))
            .unwrap();
        h.wait_for(ID).unwrap();
        h.wait_for_gone(INIT, SECOND).unwrap();
        h.press("更换已撤销的预览手机").unwrap();
        h.wait_for("确认更换手机").unwrap();
        h.clear(&format!("text:{}.{}", key(1), key(2))).unwrap();
        h.wait_for_gone("确认更换手机", SECOND).unwrap();
        paste(&mut h);
        h.press("核对换机指纹").unwrap();
        h.wait_for("更换已撤销的预览手机").unwrap();
        h.wait_for_gone("确认更换手机", SECOND).unwrap();
        h.press(CANCEL).unwrap();
        h.wait_for_gone(ID, SECOND).unwrap();
    }
}
