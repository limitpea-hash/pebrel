//! Port discovery is scoped to a single editor. Opening the picker must not
//! probe devices or override a manually entered port when a scan completes.
use std::rc::Rc;

use gpui::AppContext as _;
use gpui_component::menu::PopupMenuItem;

use super::editor::{editor_field, editor_hint, editor_input};
use super::*;
use crate::platform::serial_port;
use crate::serial_session::{Flow, Parity, SerialConfig, StopBits};

#[derive(Clone)]
pub(super) struct Draft {
    config: SerialConfig,
    ports: Vec<String>,
    scan: Option<Rc<gpui::Task<()>>>,
    error: Option<String>,
}

impl Draft {
    pub(super) fn destination(
        &self,
        pane: &SettingsPane,
        cx: &gpui::App,
    ) -> Result<String, SshValidationError> {
        let mut config = self.config.clone();
        let port = pane.ssh_destination_input.read(cx).value();
        let port = port.trim();
        if port.contains(',') || port.starts_with(crate::serial_session::SCHEME) {
            return Err(SshValidationError::SerialPort);
        }
        config.port = port.to_owned();
        config.baud = pane
            .serial_baud_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n != 0)
            .ok_or(SshValidationError::SerialBaud)?;
        config.max_lines =
            SerialConfig::parse_lines(pane.serial_lines_input.read(cx).value().as_str())
                .ok_or(SshValidationError::SerialLines)?;
        let address = config.to_string();
        address.parse::<SerialConfig>().map_err(|_| SshValidationError::SerialPort)?;
        if let Some(original) =
            pane.ssh_editor.as_ref().and_then(|e| e.original_destination.as_ref())
            && original.parse::<SerialConfig>().ok().as_ref() == Some(&config)
        {
            return Ok(original.clone());
        }
        Ok(address)
    }
}

impl SettingsPane {
    pub(super) fn serial_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let language = crate::gpui_shell::config::ui_language(cx);
        v_flex()
            .w_full()
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .text_size(px(22.0))
                            .line_height(px(30.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(language.text(Message::SerialTitle)),
                    )
                    .child(
                        Button::new("serial-add")
                            .debug_selector(|| "serial-add".into())
                            .icon(IconName::Plus)
                            .label(language.text(Message::SerialAdd))
                            .small()
                            .h(px(32.0))
                            .primary()
                            .disabled(self.ssh_library.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_serial(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .line_height(px(21.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(language.text(Message::SerialSubtitle)),
            )
            .into_any_element()
    }

    pub(super) fn connect_serial_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.ssh_editor.as_ref().and_then(|editor| editor.serial.as_ref()) else {
            return;
        };
        match draft.destination(self, cx) {
            Ok(destination) => {
                self.ssh_status = None;
                self.close_ssh_editor(window, cx);
                cx.emit(SettingsPaneEvent::ConnectSerialOnce(destination));
            },
            Err(error) => {
                self.ssh_status = Some(SshStatus::Validation(error));
                cx.notify();
            },
        }
    }

    pub(super) fn add_serial(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ssh_library.busy || self.ssh_editor.is_some() {
            return;
        }
        self.open_ssh_editor(None, window, cx);
        let mut config = SerialConfig::new(String::new());
        config.options.keys = true;
        self.edit_serial(config, window, cx);
    }

    pub(super) fn edit_serial(
        &mut self,
        config: SerialConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.ssh_editor.as_mut() else { return };
        editor.auth = crate::ssh_profiles::SshAuthMode::Auto;
        editor.save_password = false;
        editor.private_keys.clear();
        self.serial_lines_input
            .update(cx, |input, cx| input.set_value(config.max_lines.to_string(), window, cx));
        self.serial_baud_input
            .update(cx, |input, cx| input.set_value(config.baud.to_string(), window, cx));
        self.ssh_destination_input.update(cx, |input, cx| {
            input.set_placeholder(serial_port::PORT_EXAMPLE, window, cx);
            input.set_value(config.port.clone(), window, cx);
        });
        editor.serial = Some(Draft { config, ports: Vec::new(), scan: None, error: None });
        self.scan_serial(cx);
    }

    fn scan_serial(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.ssh_editor.as_mut() else { return };
        let id = editor.id;
        let Some(draft) = editor.serial.as_mut() else { return };
        if draft.scan.is_some() {
            return;
        }
        draft.error = None;
        draft.scan = Some(Rc::new(cx.spawn(async move |this, cx| {
            let ports = cx.background_spawn(async { serial_port::available_ports() }).await;
            let _ = this.update(cx, |pane, cx| {
                let Some(draft) =
                    pane.ssh_editor.as_mut().filter(|e| e.id == id).and_then(|e| e.serial.as_mut())
                else {
                    return;
                };
                draft.scan = None;
                match ports {
                    Ok(ports) => draft.ports = ports,
                    Err(error) => {
                        draft.ports.clear();
                        draft.error = Some(error.to_string());
                    },
                }
                cx.notify();
            });
        })));
        cx.notify();
    }

    pub(super) fn serial_fields(
        &self,
        draft: &Draft,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let language = crate::gpui_shell::config::ui_language(cx);
        let t = |id| language.text(id);
        let config = &draft.config;
        let opts = config.options;
        let id = self.ssh_editor.as_ref().unwrap().id;
        let owner = cx.entity().downgrade();
        let scanning = draft.scan.is_some();
        let ports = draft.ports.clone();
        let port_control = h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(editor_input(
                &self.ssh_destination_input,
                t(Message::SerialPort),
                window,
                cx,
            )))
            .child(
                Button::new("serial-ports")
                    .small()
                    .label(t(Message::SerialChoose))
                    .h(px(SSH_EDITOR_CTL_H))
                    .dropdown_caret(true)
                    .disabled(scanning || ports.is_empty())
                    .dropdown_menu(move |mut menu, _, _| {
                        for port in &ports {
                            let owner = owner.clone();
                            let value = port.clone();
                            menu = menu.item(PopupMenuItem::new(port.clone()).on_click(
                                move |_, window, cx| {
                                    let _ = owner.update(cx, |pane, cx| {
                                        if pane.ssh_editor.as_ref().map(|e| e.id) == Some(id) {
                                            pane.ssh_destination_input.update(cx, |input, cx| {
                                                input.set_value(value.clone(), window, cx)
                                            });
                                            pane.touch_ssh_editor(cx);
                                        }
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            )
            .child(
                Button::new("serial-refresh")
                    .small()
                    .label(t(Message::SerialRefresh))
                    .h(px(SSH_EDITOR_CTL_H))
                    .loading(scanning)
                    .disabled(scanning)
                    .on_click(cx.listener(|pane, _, _, cx| pane.scan_serial(cx))),
            );
        let owner = cx.entity().downgrade();
        let baud_control = h_flex()
            .gap_1()
            .child(div().flex_1().min_w_0().child(editor_input(
                &self.serial_baud_input,
                t(Message::SerialBaud),
                window,
                cx,
            )))
            .child(
                Button::new("serial-rates")
                    .small()
                    .h(px(SSH_EDITOR_CTL_H))
                    .label(t(Message::SerialChoose))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for rate in serial_port::baud_presets() {
                            let owner = owner.clone();
                            menu = menu.item(PopupMenuItem::new(rate.to_string()).on_click(
                                move |_, window, cx| {
                                    let _ = owner.update(cx, |pane, cx| {
                                        if pane.ssh_editor.as_ref().map(|e| e.id) == Some(id) {
                                            pane.serial_baud_input.update(cx, |input, cx| {
                                                input.set_value(rate.to_string(), window, cx)
                                            });
                                            pane.touch_ssh_editor(cx);
                                        }
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            );
        let long_stop = serial_port::long_stop_bits(config.data_bits);
        let mut stop = vec![(StopBits::One, "1")];
        if long_stop == StopBits::OneAndHalf || config.stop_bits == StopBits::OneAndHalf {
            stop.push((StopBits::OneAndHalf, "1.5"));
        }
        if long_stop == StopBits::Two || config.stop_bits == StopBits::Two {
            stop.push((StopBits::Two, "2"));
        }
        let mut body =
            v_flex().w_full().gap_3().child(editor_field(t(Message::SerialPort), port_control));
        if let Some(SshStatus::Validation(error)) = &self.ssh_status {
            body = body
                .child(div().text_xs().text_color(cx.theme().danger).child(error.text(language)));
        }
        if let Some(error) = &draft.error {
            body = body.child(editor_hint(
                language.format(Message::SerialScanError, &[("error", error)]),
                cx,
            ));
        } else if draft.ports.is_empty() && !scanning {
            body = body.child(editor_hint(t(Message::SerialEmpty), cx));
        }
        body.child(
            h_flex().gap_3().child(editor_field(t(Message::SerialBaud), baud_control)).child(
                choice(
                    "serial-data",
                    t(Message::SerialData),
                    config.data_bits,
                    vec![(5, "5"), (6, "6"), (7, "7"), (8, "8")],
                    |c, n| {
                        c.data_bits = n;
                        if c.stop_bits != serial_port::long_stop_bits(n) {
                            c.stop_bits = StopBits::One;
                        }
                    },
                    cx,
                ),
            ),
        )
        .child(
            h_flex()
                .gap_3()
                .child(choice(
                    "serial-parity",
                    t(Message::SerialParity),
                    config.parity,
                    vec![
                        (Parity::None, t(Message::SerialNone)),
                        (Parity::Odd, t(Message::SerialOdd)),
                        (Parity::Even, t(Message::SerialEven)),
                    ],
                    |c, p| c.parity = p,
                    cx,
                ))
                .child(choice(
                    "serial-stop",
                    t(Message::SerialStop),
                    config.stop_bits,
                    stop,
                    |c, s| c.stop_bits = s,
                    cx,
                )),
        )
        .child(
            h_flex()
                .gap_3()
                .child(choice(
                    "serial-flow",
                    t(Message::SerialFlow),
                    opts.flow,
                    vec![
                        (Flow::None, t(Message::SerialNone)),
                        (Flow::Software, "XON/XOFF"),
                        (Flow::Hardware, "RTS/CTS"),
                    ],
                    |c, f| c.options.flow = f,
                    cx,
                ))
                .child(choice(
                    "serial-codec",
                    t(Message::SerialEncoding),
                    opts.gbk,
                    vec![(false, "UTF-8"), (true, "GBK")],
                    |c, g| c.options.gbk = g,
                    cx,
                )),
        )
        .child(
            Checkbox::new("serial-echo").checked(opts.echo).label(t(Message::SerialEcho)).on_click(
                cx.listener(|pane, value: &bool, _, cx| {
                    if let Some(draft) = pane.ssh_editor.as_mut().and_then(|e| e.serial.as_mut()) {
                        draft.config.options.echo = *value;
                    }
                    pane.touch_ssh_editor(cx);
                }),
            ),
        )
        .child(
            Checkbox::new("serial-keys").checked(opts.keys).label(t(Message::SerialKeys)).on_click(
                cx.listener(|pane, value: &bool, _, cx| {
                    if let Some(draft) = pane.ssh_editor.as_mut().and_then(|e| e.serial.as_mut()) {
                        draft.config.options.keys = *value;
                    }
                    pane.touch_ssh_editor(cx);
                }),
            ),
        )
        .when(opts.keys, |body| body.child(editor_hint(t(Message::SerialHelp), cx)))
        .child(
            h_flex()
                .gap_3()
                .child(editor_field(
                    t(Message::SerialMaxLines),
                    editor_input(&self.serial_lines_input, t(Message::SerialMaxLines), window, cx),
                ))
                .child(editor_field(
                    t(Message::SerialName),
                    editor_input(&self.ssh_label_input, t(Message::SerialName), window, cx),
                )),
        )
        .child(editor_hint(t(Message::SerialLogHint), cx))
        .child(self.host_organization_fields(window, cx))
    }
}

fn choice<T: Copy + Eq + 'static>(
    id: &'static str,
    label: &'static str,
    selected: T,
    items: Vec<(T, &'static str)>,
    apply: fn(&mut SerialConfig, T),
    cx: &Context<SettingsPane>,
) -> gpui::Div {
    let owner = cx.entity().downgrade();
    let current = items.iter().find(|(item, _)| *item == selected).map_or("—", |item| item.1);
    editor_field(
        label,
        Button::new(id)
            .small()
            .label(current)
            .w_full()
            .h(px(SSH_EDITOR_CTL_H))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for &(value, title) in &items {
                    let owner = owner.clone();
                    menu =
                        menu.item(PopupMenuItem::new(title).checked(value == selected).on_click(
                            move |_, _, cx| {
                                let _ = owner.update(cx, |pane, cx| {
                                    if let Some(draft) =
                                        pane.ssh_editor.as_mut().and_then(|e| e.serial.as_mut())
                                    {
                                        apply(&mut draft.config, value);
                                        pane.touch_ssh_editor(cx);
                                    }
                                });
                            },
                        ));
                }
                menu
            }),
    )
}
