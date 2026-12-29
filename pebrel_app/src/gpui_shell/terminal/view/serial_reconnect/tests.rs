use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use gpui_component::Root;
use std::cell::Cell;
use std::rc::Rc;

fn draw(window: &mut VisualTestContext) {
    window.run_until_parked();
    window.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn serial_disconnect_preserves_grid_and_accepts_click_and_keyboard_retry(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::gpui_shell::terminal::init(cx);
        crate::gpui_shell::math_view::register(cx);
        cx.set_global(Settings::load(pebrel_settings::ThemeName::Nord));
    });
    // An invalid baud always fails before opening a physical device.
    let destination = "serial:COM3,0,8N1,keys";
    let mut result = None;
    let (_, window) = cx.add_window_view(|window, cx| {
        let terminal = cx.new(|cx| {
            TerminalView::new(
                42,
                (80, 24),
                TerminalLaunch::Serial { destination: destination.into(), temporary: true },
                window,
                cx,
            )
        });
        terminal.read(cx).focus_handle.clone().focus(window, cx);
        result = Some(terminal.clone());
        Root::new(terminal, window, cx)
    });
    let view = result.unwrap();
    window.simulate_resize(gpui::size(px(700.0), px(500.0)));
    window.update(|window, _| window.activate_window());
    draw(window);
    let closed = Rc::new(Cell::new(0));
    let _subscription = window.update(|_, cx| {
        let closed = closed.clone();
        cx.subscribe(&view, move |_, event, _| match event {
            TerminalViewEvent::Exited => panic!("a serial disconnect must not end the pane"),
            TerminalViewEvent::RequestClose => closed.set(closed.get() + 1),
            _ => {},
        })
    });
    let failure = view.read_with(window, |view, _| {
        assert!(view.retain_on_exit());
        assert!(!view.local_session_failed());
        assert!(view.serial_connect_task.is_none());
        view.exited.clone().unwrap()
    });
    assert!(window.debug_bounds("failed-session-choose-shell").is_none());
    let term = view.update(window, |view, cx| {
        super::super::startup_tests::feed(view, b"preserved");
        view.exited = Some("retry me".into());
        cx.notify();
        Arc::clone(&view.session.as_ref().unwrap().term)
    });
    draw(window);
    assert!(window.debug_bounds("serial-export").is_some());
    let retry = window.debug_bounds("serial-retry").expect("retry button");
    window.simulate_click(retry.center(), Modifiers::default());
    draw(window);
    assert_eq!(view.read_with(window, |view, _| view.exited.clone()), Some(failure.clone()));

    for _ in 0..2 {
        let (sender, receiver) = EventLoopSender::standalone().unwrap();
        view.update(window, |view, cx| view.finish_serial_connect(Ok(sender), cx));
        draw(window);
        assert!(window.debug_bounds("serial-retry").is_none());
        window.simulate_keystrokes("r");
        assert!(
            receiver.try_iter().any(|msg| matches!(msg, Msg::Input(data) if data.as_ref() == b"r"))
        );
        // Use the actual event mailbox twice. A pump that quits on the first Exit
        // leaves the next disconnect invisible.
        window.update(|_, _| term.lock().exit());
        draw(window);
        assert!(window.debug_bounds("serial-disconnected").is_some());
        window.simulate_keystrokes("enter x");
        assert_eq!(closed.get(), 0);
        assert!(!receiver.try_iter().any(|msg| matches!(msg, Msg::Input(_))));
        window.simulate_keystrokes("r");
        draw(window);
        view.read_with(window, |view, _| {
            assert_eq!(view.exited.as_deref(), Some(failure.as_str()));
            assert_eq!(view.serial_destination(), Some(destination));
            assert!(matches!(
                view.session_launch,
                crate::session::LaunchSession::Serial { temporary: true, .. }
            ));
            assert!(Arc::ptr_eq(&view.session.as_ref().unwrap().term, &term));
        });
    }
    let close = window.debug_bounds("serial-close").unwrap();
    window.simulate_click(close.center(), Modifiers::default());
    draw(window);
    assert_eq!(closed.get(), 1);
}
