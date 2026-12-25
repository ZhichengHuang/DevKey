//! Explicit end-to-end diagnostics for a single, previously verified plan.
use super::*;
use serde::Deserialize;
use std::time::{Duration, Instant, SystemTime};

const HTTPS: &str = "The planned HTTPS route did not return a verified encrypted receipt. Check DNS, TLS, the connector and edge rules.";
const NO_READ: &str =
    "No new signed inbox read confirmed. Check the paired phone, refresh and try again.";
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
pub(super) enum Route<'a> {
    Private,
    Https(&'a str),
}

impl Route<'_> {
    fn error(self) -> &'static str {
        match self {
            Self::Private => BRIDGE,
            Self::Https(_) => HTTPS,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt<'a> {
    version: u8,
    preview: bool,
    route: &'a str,
    status: &'a str,
    // null explicitly means that no inbox read was observed. Reject omission.
    #[serde(deserialize_with = "Option::deserialize")]
    last_inbox_seconds: Option<u64>,
}

pub(super) fn receipt(
    bytes: &[u8],
    success: bool,
    system: bool,
    route: Route<'_>,
) -> Result<Option<u64>> {
    let expected = match route {
        Route::Private => "private",
        Route::Https(_) => "https",
    };
    if !success || bytes.len() > 1024 {
        return Err(route.error());
    }
    let r: Receipt<'_> = serde_json::from_slice(bytes).map_err(|_| route.error())?;
    if r.version != 1 || r.preview == system || r.route != expected || r.status != "verified" {
        return Err(route.error());
    }
    Ok(r.last_inbox_seconds)
}

fn request(helper: &Path, home: &Path, system: bool, route: Route<'_>) -> Command {
    let mut cmd = command(helper, home);
    if system {
        cmd.arg("--system");
    }
    cmd.arg("bridge-check");
    match route {
        Route::Private => cmd.arg("--private"),
        Route::Https(host) => cmd.args(["--https", host]),
    };
    cmd
}

fn inspect(helper: &Path, home: &Path, system: bool, route: Route<'_>) -> Result<Option<u64>> {
    let out = request(helper, home, system, route)
        .output()
        .map_err(|_| route.error())?;
    receipt(&out.stdout, out.status.success(), system, route)
}

pub(super) fn read_private(helper: &Path, home: &Path, system: bool) -> Result<Option<u64>> {
    inspect(helper, home, system, Route::Private)
}

pub(super) struct Probe<'a> {
    helper: &'a Path,
    home: &'a Path,
    bridge: &'a Bridge,
}

impl<'a> Probe<'a> {
    pub(super) fn new(helper: &'a Path, home: &'a Path, bridge: &'a Bridge) -> Self {
        Self {
            helper,
            home,
            bridge,
        }
    }

    pub(super) fn private(&self) -> Result<Option<u64>> {
        read_private(self.helper, self.home, self.bridge.system)
    }

    pub(super) fn online(
        &self,
        inbox: bool,
        recheck: impl Fn() -> Result<()>,
    ) -> Result<serde_json::Value> {
        self.private()?;
        recheck()?;
        self.https()?;
        recheck()?;
        if inbox {
            self.wait_inbox()?;
        } else {
            self.private()?;
        }
        recheck()?;
        Ok(serde_json::json!({
            "version":1, "preview":!self.bridge.system, "private":true, "https":true,
            "freshSignedInbox":inbox.then_some(true)
        }))
    }

    fn https(&self) -> Result<()> {
        inspect(
            self.helper,
            self.home,
            self.bridge.system,
            Route::Https(&self.bridge.host),
        )?;
        Ok(())
    }

    pub(super) fn wait_inbox(&self) -> Result<()> {
        eprintln!(
            "Refresh requests now on the paired iPhone. A new signed inbox read must be observed within 60 seconds."
        );
        let start = Instant::now();
        let wall = SystemTime::now();
        wait(
            || self.private(),
            || Ok((start.elapsed(), wall.elapsed().map_err(|_| NO_READ)?)),
            std::thread::sleep,
        )
    }
}

// The helper samples a floored age *before* doing its encrypted round trip.
// Use elapsed time before invoking it, never reply time. A slow challenge must
// not turn a stale read into a new one. Reject ambiguous same-second samples.
fn wait(
    mut sample: impl FnMut() -> Result<Option<u64>>,
    clocks: impl Fn() -> Result<(Duration, Duration)>,
    mut pause: impl FnMut(Duration),
) -> Result<()> {
    let elapsed = || {
        let (mono, wall) = clocks()?;
        if mono >= WINDOW || wall >= WINDOW || mono.abs_diff(wall) >= Duration::from_secs(2) {
            return Err(NO_READ);
        }
        Ok(mono.min(wall))
    };
    for _ in 0..30 {
        pause(Duration::from_secs(2).min(WINDOW - elapsed()?));
        let before = elapsed()?;
        let age = sample()?;
        elapsed()?;
        if age.is_some_and(|seconds| seconds < before.as_secs()) {
            return Ok(());
        }
    }
    Err(NO_READ)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    #[test]
    fn https_checks_pin_host_route_mode_and_receipt_schema() {
        let route = Route::Https("studio.example.org");
        for system in [false, true] {
            let cmd = request(
                Path::new("/trusted/devkey"),
                Path::new("/home"),
                system,
                route,
            );
            let mut args = vec!["bridge-check", "--https", "studio.example.org"];
            if system {
                args.insert(0, "--system");
            }
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), args);
            assert_eq!(cmd.get_current_dir(), Some(Path::new("/")));
            assert_eq!(cmd.get_envs().count(), 2);
            let valid = json!({"preview":!system,"route":"https","version":1,"status":"verified","lastInboxSeconds":19});
            let bytes = serde_json::to_vec(&valid).unwrap();
            assert_eq!(receipt(&bytes, true, system, route), Ok(Some(19)));
            assert_eq!(receipt(&bytes, false, system, route), Err(HTTPS));
            assert_eq!(receipt(&bytes, true, !system, route), Err(HTTPS));
            assert_eq!(receipt(&bytes, true, system, Route::Private), Err(BRIDGE));
            for (k, v) in [
                ("version", json!(2)),
                ("route", json!("private")),
                ("route", json!("local")),
                ("status", json!("unverified")),
                ("status", json!("phoneRevoked")),
                ("lastInboxSeconds", json!(-1)),
                ("lastInboxSeconds", json!(false)),
                ("extra", json!(0)),
            ] {
                let mut bad = valid.clone();
                bad[k] = v;
                assert_eq!(
                    receipt(bad.to_string().as_bytes(), true, system, route),
                    Err(HTTPS)
                );
            }
            let mut missing = valid;
            missing.as_object_mut().unwrap().remove("lastInboxSeconds");
            assert_eq!(
                receipt(missing.to_string().as_bytes(), true, system, route),
                Err(HTTPS)
            );
            let mut long = bytes.clone();
            long.resize(1025, b' ');
            assert_eq!(receipt(&long, true, system, route), Err(HTTPS));
            let repeated = [bytes.as_slice(), bytes.as_slice()].concat();
            assert_eq!(receipt(&repeated, true, system, route), Err(HTTPS));
        }
    }

    #[test]
    fn new_signed_read_excludes_old_null_ambiguous_and_late_samples() {
        let time = Cell::new(Duration::ZERO);
        let clocks = || Ok((time.get(), time.get()));
        let pause = |d| time.set(time.get() + d);
        for sample in [None, Some(0), Some(1), Some(u64::MAX)] {
            time.set(Duration::ZERO);
            let stale = || Ok(sample.map(|a| a.saturating_add(time.get().as_secs())));
            assert_eq!(wait(stale, clocks, pause), Err(NO_READ));
            assert_eq!(time.get(), WINDOW);
        }
        time.set(Duration::ZERO);
        let mut responses = [None, Some(4), Some(5)].into_iter();
        wait(|| Ok(responses.next().unwrap()), clocks, pause).unwrap();
        assert_eq!(time.get(), Duration::from_secs(6));
        time.set(Duration::ZERO);
        let mut count = 0;
        let slow = || {
            count += 1;
            let age = time.get().as_secs();
            pause(Duration::from_secs(4));
            Ok(Some(age))
        };
        assert_eq!(wait(slow, clocks, pause), Err(NO_READ));
        assert!(count > 1);
        time.set(Duration::ZERO);
        assert_eq!(
            wait(
                || {
                    time.set(WINDOW);
                    Ok(Some(0))
                },
                clocks,
                pause
            ),
            Err(NO_READ)
        );
        time.set(Duration::ZERO);
        assert_eq!(wait(|| Err(BRIDGE), clocks, pause), Err(BRIDGE));
        assert_eq!(time.get(), Duration::from_secs(2));
    }

    #[test]
    fn clock_divergence_or_sleep_stops_observation() {
        for (m, w) in [(0, 2), (3, 1), (60, 60), (59, 60), (60, 59)] {
            let clocks = || Ok((Duration::from_secs(m), Duration::from_secs(w)));
            assert_eq!(wait(|| panic!(), clocks, |_| panic!()), Err(NO_READ));
        }
        assert_eq!(
            wait(|| panic!(), || Err(NO_READ), |_| panic!()),
            Err(NO_READ)
        );
    }
}
