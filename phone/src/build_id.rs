//! Local display only. Never accept an identifier from a URL, a server,
//! a pairing or the Keychain. No value is used to authorize any operation.
use nsh_base::theme;
use nsh_core::prelude::*;

#[cfg(target_os = "ios")]
pub(super) fn current() -> Option<String> {
    use objc2_foundation::{NSBundle, NSString};
    let key = NSString::from_str("DevKeyDevelopmentBuildID");
    // Read only the unlocalized signed Info.plist.
    let dict = NSBundle::mainBundle().infoDictionary()?;
    let raw = dict.objectForKey(&key)?;
    display(&raw.downcast_ref::<NSString>()?.to_string())
}

#[cfg(not(target_os = "ios"))]
pub(super) fn current() -> Option<String> {
    None
}

#[cfg(any(test, target_os = "ios"))]
fn display(id: &str) -> Option<String> {
    if id.len() != 35
        || !id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 17 | 26) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'A'..=b'F').contains(&b)
            }
        })
    {
        return None;
    }
    Some(format!("{}\n{}", &id[..17], &id[18..]))
}

pub(super) fn card(code: String) -> impl IntoElement {
    view()
        .gap_2()
        .p_3()
        .rounded(px(12.))
        .bg(move || theme().secondary)
        .child(text("开发包编号").font_weight(FontWeight::SEMIBOLD))
        .child(text(code))
        .child(
            text("按顺序与 Mac 打包时的四组编号核对。配对时请另行核对连接指纹。")
                .text_color(move || theme().muted_foreground),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "ABCDEF01-12345678-FAFA1234-87654321";

    #[test]
    fn only_a_canonical_local_build_id_can_be_shown() {
        for invalid in [
            String::new(),
            ID.to_ascii_lowercase(),
            ID.replace('-', " "),
            ID.replace("FAFA", "FAGA"),
            ID.replace("AB", "é"),
            format!("{ID}\n"),
            ID[..34].to_owned(),
            format!("devkey-pair://{ID}"),
        ] {
            assert!(display(&invalid).is_none());
        }
    }

    #[component]
    fn Sample() -> impl IntoElement {
        card(display(ID).unwrap())
    }

    #[test]
    fn development_id_card_preserves_all_four_groups_without_actions() {
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Sample,
            >()))
            .unwrap();
        app.wait_for("开发包编号").unwrap();
        app.wait_for("ABCDEF01-12345678\nFAFA1234-87654321")
            .unwrap();
        assert!(!app.shows("刷新申请") && !app.shows("复制配对码"));
    }
}
