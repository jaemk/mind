#![cfg(test)]

use super::*;
use std::sync::Arc;

/// A writer the test can read back.
#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buf {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn progress(delay: Duration, unicode: bool, width: usize) -> (Progress, Buf) {
    let buf = Buf::default();
    let cfg = Config {
        delay,
        unicode,
        color: false,
        width: Some(width),
    };
    (Progress::new(cfg, Box::new(buf.clone())), buf)
}

fn inputs() -> Inputs {
    Inputs {
        setting: Setting::Auto,
        no_progress: false,
        json: false,
        stderr_tty: true,
        term_dumb: false,
        ci: false,
    }
}

// spec: PRG-2
#[test]
fn parse_setting_reads_always_and_never_else_auto() {
    assert_eq!(parse_setting(Some("always")), Setting::Always);
    assert_eq!(parse_setting(Some(" NEVER ")), Setting::Never);
    assert_eq!(parse_setting(Some("")), Setting::Auto);
    assert_eq!(parse_setting(Some("sometimes")), Setting::Auto);
    assert_eq!(parse_setting(None), Setting::Auto);
}

// spec: PRG-2
#[test]
fn auto_needs_a_terminal_and_no_dumb_term_or_ci() {
    assert_eq!(decide(&inputs()), Some(SHOW_DELAY));
    for off in [
        Inputs {
            stderr_tty: false,
            ..inputs()
        },
        Inputs {
            term_dumb: true,
            ..inputs()
        },
        Inputs {
            ci: true,
            ..inputs()
        },
    ] {
        assert_eq!(decide(&off), None, "{off:?}");
    }
}

// spec: PRG-2
#[test]
fn json_flag_and_never_turn_it_off_even_over_always() {
    for off in [
        Inputs {
            json: true,
            setting: Setting::Always,
            ..inputs()
        },
        Inputs {
            no_progress: true,
            setting: Setting::Always,
            ..inputs()
        },
        Inputs {
            setting: Setting::Never,
            ..inputs()
        },
    ] {
        assert_eq!(decide(&off), None, "{off:?}");
    }
}

// spec: PRG-2 PRG-3
#[test]
fn always_draws_with_no_delay_off_a_terminal_and_in_ci() {
    let i = Inputs {
        setting: Setting::Always,
        stderr_tty: false,
        term_dumb: true,
        ci: true,
        ..inputs()
    };
    assert_eq!(decide(&i), Some(Duration::ZERO));
}

#[test]
fn ci_value_reading() {
    assert!(is_ci(Some("true")));
    assert!(is_ci(Some("1")));
    assert!(!is_ci(Some("")));
    assert!(!is_ci(Some("0")));
    assert!(!is_ci(Some("false")));
    assert!(!is_ci(None));
}

// spec: PRG-1
#[test]
fn a_step_draws_its_label_and_clears_when_it_ends() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    {
        let _s = p.step("cloning repo");
    }
    assert_eq!(buf.text(), format!("{CLEAR}| cloning repo{CLEAR}"));
}

// spec: PRG-3
#[test]
fn auto_delay_keeps_a_fast_step_off_the_screen() {
    let (p, buf) = progress(Duration::from_secs(60), false, 80);
    {
        let _s = p.step("fast");
        p.tick();
    }
    assert_eq!(
        buf.text(),
        "",
        "a step that ends before the delay draws nothing"
    );
}

// spec: PRG-3
#[test]
fn the_delay_runs_from_the_outermost_step_and_restarts_after_a_break() {
    let delay = Duration::from_millis(50);
    let (p, buf) = progress(delay, false, 80);
    let outer = p.step("outer");
    std::thread::sleep(delay * 2);
    p.tick();
    let inner = p.step("inner");
    assert!(
        buf.text().ends_with("inner"),
        "a step nested in a drawn one shows at once: {:?}",
        buf.text()
    );
    drop(inner);
    drop(outer);
    let after = buf.text();
    drop(p.step("next"));
    assert_eq!(buf.text(), after, "a new step starts the clock again");
}

// spec: PRG-1
#[test]
fn nested_step_shows_innermost_then_restores_outer() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let outer = p.step("outer");
    {
        let _inner = p.step("inner");
    }
    drop(outer);
    let t = buf.text();
    let inner = t.find("inner").unwrap();
    let back = t.rfind("outer").unwrap();
    assert!(back > inner, "outer label redrawn after inner ends: {t:?}");
    assert!(t.ends_with(CLEAR), "{t:?}");
}

// spec: PRG-1
#[test]
fn set_relabels_the_live_step() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let s = p.step("syncing sources (0/2)");
    s.set("syncing sources (1/2)");
    drop(s);
    assert!(
        buf.text().contains("| syncing sources (1/2)"),
        "{}",
        buf.text()
    );
}

// spec: PRG-5
#[test]
fn suspend_clears_before_the_closure_and_redraws_after() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let _s = p.step("working");
    let seen = p.suspend(|| buf.text());
    assert!(
        seen.ends_with(CLEAR),
        "the line is cleared before the closure writes: {seen:?}"
    );
    assert!(buf.text().ends_with("| working"), "{:?}", buf.text());
}

// spec: PRG-5
#[test]
fn nothing_draws_while_suspended() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    p.suspend(|| {
        let _s = p.step("inside");
        p.tick();
    });
    assert_eq!(buf.text(), "");
}

// spec: PRG-6
#[test]
fn may_not_draw_while_suspended_or_hidden() {
    let (p, _buf) = progress(Duration::ZERO, false, 80);
    assert!(p.may_draw());
    assert!(!p.suspend(|| p.may_draw()), "suspended: git may prompt");
    assert!(p.may_draw());
    p.set_hidden(true);
    assert!(!p.may_draw());
}

// spec: PRG-10
#[test]
fn on_screen_follows_the_drawn_line() {
    let (p, _buf) = progress(Duration::ZERO, false, 80);
    let s = p.step("x");
    assert!(p.on_screen.load(Ordering::SeqCst));
    p.suspend(|| assert!(!p.on_screen.load(Ordering::SeqCst)));
    assert!(p.on_screen.load(Ordering::SeqCst), "redrawn after suspend");
    drop(s);
    assert!(!p.on_screen.load(Ordering::SeqCst));
}

/// A draw already past its `stopped` check when `stop` runs finishes
/// before `stop` answers, so the line it puts up is the one erased.
// spec: PRG-10
#[test]
fn stop_waits_for_a_draw_in_flight() {
    let (p, _buf) = progress(Duration::ZERO, false, 80);
    p.drawing.store(true, Ordering::SeqCst);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(1));
            p.on_screen.store(true, Ordering::SeqCst);
            p.drawing.store(false, Ordering::SeqCst);
        });
        assert!(p.stop(), "the in-flight line is reported for erasing");
    });
}

/// A draw after `stop` writes nothing.
// spec: PRG-10
#[test]
fn no_draw_after_stop() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let _s = p.step("x");
    let before = buf.text();
    assert!(p.stop());
    p.tick();
    assert_eq!(buf.text(), before);
    assert!(!p.drawing.load(Ordering::SeqCst));
}

// spec: PRG-10
#[test]
fn stop_reports_a_drawn_line_once_and_ends_drawing() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let s = p.step("working");
    assert!(p.stop(), "a drawn line is reported for erasing");
    assert!(!p.stop(), "and only once");
    let at_stop = buf.text();
    p.tick();
    s.set("next");
    p.set_hidden(false);
    p.tick();
    assert_eq!(buf.text(), at_stop, "nothing draws after a stop");
    drop(s);

    let (idle, _) = progress(Duration::ZERO, false, 80);
    assert!(!idle.stop(), "nothing on screen, nothing to erase");
}

// spec: PRG-9
#[test]
fn hidden_clears_and_blocks_drawing_until_shown() {
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let _s = p.step("working");
    p.set_hidden(true);
    let at_hide = buf.text();
    assert!(at_hide.ends_with(CLEAR), "{at_hide:?}");
    p.tick();
    assert_eq!(buf.text(), at_hide, "no draw while hidden");
    p.set_hidden(false);
    p.tick();
    assert!(buf.text().ends_with("working"), "{:?}", buf.text());
}

// spec: PRG-7
#[test]
fn label_is_sanitized_and_cut_to_the_width() {
    let (p, buf) = progress(Duration::ZERO, false, 20);
    drop(p.step("a\x1b[31mbcdefghijklmnopqrstuvwxyz\nnext"));
    let t = buf.text();
    let drawn = t.trim_start_matches(CLEAR).trim_end_matches(CLEAR);
    assert!(!drawn.contains('\x1b') && !drawn.contains('\n'), "{t:?}");
    assert_eq!(drawn, "| abcdefghijklmn...");
    assert!(crate::render::visible_width(drawn) < 20);
}

// spec: PRG-8
#[test]
fn frames_follow_the_unicode_capability() {
    let (p, buf) = progress(Duration::ZERO, true, 80);
    drop(p.step("x"));
    assert!(buf.text().contains("⠋ x"), "{:?}", buf.text());
    let (p, buf) = progress(Duration::ZERO, false, 80);
    let s = p.step("x");
    p.tick();
    drop(s);
    assert!(buf.text().contains("/ x"), "ticks advance the ASCII frame");
}

// spec: PRG-7
#[cfg(unix)]
#[test]
fn the_width_is_read_from_the_terminal_the_fd_is_on() {
    use std::os::fd::FromRawFd;
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    ws.ws_col = 123;
    ws.ws_row = 40;
    let (mut leader, mut follower) = (-1, -1);
    // SAFETY: openpty fills the two fds; each is owned by a File below.
    let rc = unsafe {
        libc::openpty(
            &mut leader,
            &mut follower,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            // A `*mut` serves both signatures: macOS takes `*mut`,
            // Linux `*const`.
            &raw mut ws,
        )
    };
    assert_eq!(rc, 0, "openpty");
    let (leader, follower) = unsafe {
        (
            std::fs::File::from_raw_fd(leader),
            std::fs::File::from_raw_fd(follower),
        )
    };
    assert_eq!(columns_of(&follower), Some(123));
    drop(leader);

    let file = std::fs::File::open("Cargo.toml").unwrap();
    assert_eq!(columns_of(&file), None, "not a terminal");
}

#[test]
fn truncate_handles_wide_chars_and_tiny_widths() {
    assert_eq!(truncate_to_width("abc", 3), "abc");
    assert_eq!(truncate_to_width("日本語テキスト", 7), "日本...");
    assert_eq!(truncate_to_width("abcdef", 2), "..");
}
