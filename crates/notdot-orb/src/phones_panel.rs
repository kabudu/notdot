//! Local owner controls only. Phone names and pairing codes are rendered as
//! text, never HTML. Results are discarded when Settings closes or changes person.
use super::{call, document, element, input, js_error, notes_panel, on};
use serde_json::{Value, json};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{HtmlDialogElement, HtmlSelectElement};

fn status(text: &str) {
    element("phones-message").set_text_content(Some(text));
}
fn child(parent: &web_sys::Element, tag: &str, text: &str) -> Result<web_sys::Element, String> {
    let node = document().create_element(tag).map_err(js_error)?;
    node.set_text_content(Some(text));
    parent.append_child(&node).map_err(js_error)?;
    Ok(node)
}
async fn invoke(command: &str, args: Value, generation: u64) {
    match call(command, args).await {
        Ok(_) => {
            if notes_panel::generation() == generation {
                refresh().await;
            }
        }
        Err(e) => {
            if notes_panel::generation() == generation {
                status(&e);
            }
        }
    }
}
async fn refresh() {
    let generation = notes_panel::generation();
    let result = call("phones_status", json!({})).await;
    if generation != notes_panel::generation() {
        return;
    }
    match result.and_then(|v| serde_wasm_bindgen::from_value::<Value>(v).map_err(|e| e.to_string()))
    {
        Err(e) => status(&e),
        Ok(v) => {
            if let Err(e) = render(&v) {
                status(&e);
            }
        }
    }
}
fn button(
    parent: &web_sys::Element,
    label: &str,
    command: &'static str,
    args: Value,
    confirm: bool,
) -> Result<(), String> {
    let b = child(parent, "button", label)?;
    b.set_attribute("type", "button").map_err(js_error)?;
    on(b.as_ref(), "click", move |_| {
        if confirm {
            let dialog = element("phones-confirm");
            element("phones-confirm-title").set_text_content(Some(
                if command == "phones_sensitive" {
                    "Allow sensitive actions?"
                } else {
                    "Remove this phone?"
                },
            ));
            element("phones-confirm-allow").set_text_content(Some(
                if command == "phones_sensitive" {
                    "Allow for 15 minutes"
                } else {
                    "Remove phone"
                },
            ));
            let _ = dialog.set_attribute("data-command", command);
            let _ = dialog.set_attribute("data-args", &args.to_string());
            element("phones-confirm-text").set_text_content(Some(if command == "phones_sensitive" { "Allow this owner's phone to erase assistant memories for 15 minutes? Every erase still needs confirmation and a fingerprint or face on that phone." } else { "Disconnect this phone and remove its access to notdot? It will need to pair again." }));
            let _ = dialog.dyn_into::<HtmlDialogElement>().unwrap().show_modal();
        } else {
            let args = args.clone();
            let generation = notes_panel::generation();
            spawn_local(async move {
                if command == "phones_decide" {
                    match call(command, args.clone()).await {
                        Ok(_) if generation == notes_panel::generation() => {
                            clear_qr();
                            pairing_status(if args["allow"] == true {
                                "Phone approved. You can now tap to talk on your phone."
                            } else {
                                "Pairing declined."
                            });
                            refresh().await;
                        }
                        Err(error) if generation == notes_panel::generation() => {
                            pairing_status(&error)
                        }
                        _ => {}
                    }
                } else {
                    invoke(command, args, generation).await;
                }
            });
        }
    });
    Ok(())
}
fn render(v: &Value) -> Result<(), String> {
    let available = v["available"].as_bool().unwrap_or(false);
    for id in [
        "phones-enable",
        "phones-offer",
        "phones-save-policy",
        "phones-revocations",
        "phones-relay-save",
    ] {
        if available {
            let _ = element(id).remove_attribute("disabled");
        } else {
            let _ = element(id).set_attribute("disabled", "");
        }
    }
    let shortcut = element("settings-pair-phone");
    if available {
        let _ = shortcut.remove_attribute("hidden");
    } else {
        let _ = shortcut.set_attribute("hidden", "");
    }
    let private_network = element("phones-private-network");
    if available && v["windows_private_network"] == true && v["running"] == true {
        let _ = private_network.remove_attribute("hidden");
    } else {
        let _ = private_network.set_attribute("hidden", "");
        element("phones-private-result").set_text_content(None);
    }
    if !available {
        status(
            v["reason"]
                .as_str()
                .unwrap_or("Phones are unavailable in this build"),
        );
        return Ok(());
    }
    input("phones-enable").set_checked(v["settings"]["enabled"].as_bool().unwrap_or(false));
    if v["running"] != true || v["settings"]["enabled"] != true {
        let _ = element("phones-offer").set_attribute("disabled", "");
        clear_qr();
    }
    let relay = v["relay_url"].as_str();
    let address = element("phones-relay-address");
    address.set_text_content(relay);
    if relay.is_some() {
        let _ = address.remove_attribute("hidden");
        let _ = element("phones-relay-remove").remove_attribute("disabled");
    } else {
        let _ = address.set_attribute("hidden", "");
        let _ = element("phones-relay-remove").set_attribute("disabled", "");
    }
    status(v["error"].as_str().unwrap_or(if v["running"] == true {
        if relay.is_some() {
            if v["relay_ready"] == true {
                "Ready on Wi-Fi and through your relay."
            } else {
                "Ready on Wi-Fi. Your relay hasn’t connected yet."
            }
        } else if v["test_relay"] == true {
            if v["relay_ready"] == true {
                "Ready on Wi-Fi and through the test relay."
            } else {
                "Ready on Wi-Fi. Connecting to the test relay…"
            }
        } else if v["windows_private_network"] == true {
            "Phone connections are on. Use the same private network to pair."
        } else {
            "Ready for phones on the same network."
        }
    } else {
        "Phone connections are off."
    }));
    let select: HtmlSelectElement = element("phones-profile").dyn_into().unwrap();
    let selected = select.value();
    select.set_text_content(None);
    for person in v["profiles"].as_array().into_iter().flatten() {
        let option = child(
            select.as_ref(),
            "option",
            person["name"].as_str().unwrap_or("Person"),
        )?;
        option
            .set_attribute("value", person["id"].as_str().unwrap_or(""))
            .map_err(js_error)?;
    }
    if !selected.is_empty() {
        select.set_value(&selected);
    }
    if element("phones-section")
        .get_attribute("data-policy-loaded")
        .is_none()
    {
        let s = &v["settings"];
        input("phones-android-package")
            .set_value(s["android_apps"][0]["package"].as_str().unwrap_or(""));
        input("phones-android-signer")
            .set_value(s["android_apps"][0]["signers"][0].as_str().unwrap_or(""));
        input("phones-apple-team").set_value(s["apple_apps"][0]["team_id"].as_str().unwrap_or(""));
        input("phones-apple-bundle")
            .set_value(s["apple_apps"][0]["bundle_id"].as_str().unwrap_or(""));
        input("phones-apple-category").set_value(
            &s["apple_categories"][0]
                .as_u64()
                .map(|v| v.to_string())
                .unwrap_or_default(),
        );
        input("phones-apple-development")
            .set_checked(s["apple_development"].as_bool().unwrap_or(false));
        let _ = element("phones-section").set_attribute("data-policy-loaded", "");
    }
    element("phones-list-status").set_text_content(Some(if v["revocations_fresh"] == true {
        "Android certificate checks are up to date."
    } else {
        "Android sensitive actions need an up-to-date certificate list. Refresh when online."
    }));
    if let Some(e) = v["revocations"]["last_error"].as_str() {
        element("phones-list-status").set_text_content(Some(e));
    }
    let pending = element("phones-pending");
    pending.set_text_content(None);
    for p in v["pending"].as_array().into_iter().flatten() {
        let row = child(&pending, "div", "")?;
        child(&row, "h4", p["name"].as_str().unwrap_or("Phone"))?;
        let code = child(&row, "p", p["code"].as_str().unwrap_or(""))?;
        code.set_class_name("phone-comparison-code");
        child(&row, "p", "Does this code match the one on your phone?")?;
        let actions = child(&row, "div", "")?;
        actions.set_class_name("phone-card-actions");
        let offer = p["offer"].clone();
        button(
            &actions,
            "Pair phone",
            "phones_decide",
            json!({"offer":offer,"allow":true}),
            false,
        )?;
        button(
            &actions,
            "Decline",
            "phones_decide",
            json!({"offer":offer,"allow":false}),
            false,
        )?;
    }
    let devices = element("phones-devices");
    devices.set_text_content(None);
    for d in v["devices"].as_array().into_iter().flatten() {
        let row = child(&devices, "div", "")?;
        child(&row, "h4", d["name"].as_str().unwrap_or("Phone"))?;
        child(
            &row,
            "p",
            if d["step_up"].is_null() {
                "Sensitive actions are not set up."
            } else {
                "Sensitive actions are set up."
            },
        )?;
        let actions = child(&row, "div", "")?;
        actions.set_class_name("phone-card-actions");
        let id = d["id"].clone();
        if d["owner"] == true && !d["step_up"].is_null() {
            let granted = d["step_up"]["granted_until_ms"]
                .as_f64()
                .is_some_and(|until| until > js_sys::Date::now());
            button(
                &actions,
                if granted {
                    "End permission"
                } else {
                    "Allow sensitive actions for 15 minutes"
                },
                "phones_sensitive",
                json!({"device":id,"allow":!granted}),
                !granted,
            )?;
        }
        button(
            &actions,
            "Remove phone",
            "phones_remove",
            json!({"device":id}),
            true,
        )?;
    }
    Ok(())
}
fn qr_dialog() -> HtmlDialogElement {
    element("phones-qr").unchecked_into()
}
fn clear_qr() {
    qr_dialog().close();
    let _ = element("phones-qr-image").remove_attribute("src");
    input("phones-code").set_value("");
    element("phones-copy-status").set_text_content(None);
    let _ = element("phones-qr").remove_attribute("data-offer");
    let _ = element("phones-manual").remove_attribute("open");
}
fn pairing_status(text: &str) {
    element("phones-pairing-status").set_text_content(Some(text));
}
fn watch_pairing(generation: u64, invitation: String, offer: String, expires: f64) {
    let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
        spawn_local(async move {
            let current = || {
                generation == notes_panel::generation()
                    && input("phones-code").value() == invitation
            };
            if !current() || js_sys::Date::now() >= expires {
                return;
            }
            let result = call("phones_status", json!({})).await;
            if !current() {
                return;
            }
            if let Ok(value) = result
                && let Ok(status) = serde_wasm_bindgen::from_value::<Value>(value)
                && status["pending"].as_array().is_some_and(|requests| {
                    requests
                        .iter()
                        .any(|request| request["offer"].as_str() == Some(&offer))
                })
            {
                clear_qr();
                pairing_status("Compare the code on your phone with the request below.");
                if let Err(error) = render(&status) {
                    pairing_status(&error);
                }
                return;
            }
            watch_pairing(generation, invitation, offer, expires);
        });
    });
    if let Some(window) = web_sys::window() {
        let _ = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 1000);
    }
}
pub fn reset() {
    input("phones-relay-code").set_value("");
    element("phones-relay-message").set_text_content(None);
    clear_qr();
    let _ = element("settings-pair-phone").set_attribute("hidden", "");
    let _ = element("phones-offer").set_attribute("disabled", "");
    pairing_status("");
    for id in ["phones-pending", "phones-devices"] {
        element(id).set_text_content(None);
    }
    let _ = element("phones-section").remove_attribute("data-policy-loaded");
    for id in [
        "phones-android-package",
        "phones-android-signer",
        "phones-apple-team",
        "phones-apple-bundle",
        "phones-apple-category",
    ] {
        input(id).set_value("");
    }
    let dialog: HtmlDialogElement = element("phones-confirm").dyn_into().unwrap();
    dialog.close();
    let _ = dialog.remove_attribute("data-command");
    let _ = dialog.remove_attribute("data-args");
}
pub fn on_open() {
    spawn_local(refresh());
}
pub fn install() {
    on(element("settings-pair-phone").as_ref(), "click", |_| {
        super::settings_navigation::open_phones();
    });
    on(element("phones-copy").as_ref(), "click", |_| {
        let field = input("phones-code");
        let code = field.value();
        if code.is_empty() {
            return;
        }
        let write = web_sys::window()
            .map(|window| window.navigator().clipboard())
            .filter(|clipboard| !wasm_bindgen::JsValue::from(clipboard.clone()).is_undefined())
            .map(|clipboard| clipboard.write_text(&code));
        spawn_local(async move {
            let copied = match write {
                Some(promise) => JsFuture::from(promise).await.is_ok(),
                None => false,
            };
            if field.value() != code {
                return;
            }
            if !copied {
                let _ = field.focus();
                field.select();
            }
            element("phones-copy-status").set_text_content(Some(if copied {
                "Pairing code copied."
            } else {
                "Code selected. Press Ctrl+C or Command+C to copy it."
            }));
        });
    });
    for (id, remove) in [("phones-relay-save", false), ("phones-relay-remove", true)] {
        on(element(id).as_ref(), "click", move |_| {
            let field = input("phones-relay-code");
            let message = element("phones-relay-message");
            let code = (!remove).then(|| field.value());
            if code.as_deref().is_some_and(|code| code.trim().is_empty()) {
                message.set_text_content(Some("Paste the setup code from your relay server."));
                return;
            }
            field.set_value("");
            let g = notes_panel::generation();
            spawn_local(async move {
                let result = call("phones_set_relay", json!({"code":code})).await;
                if g != notes_panel::generation() {
                    return;
                }
                match result {
                    Ok(_) => {
                        clear_qr();
                        message.set_text_content(Some(if remove {
                            "Relay removed. Phones can still connect on the same network."
                        } else {
                            "Relay saved. Scan a fresh QR code to give a phone access."
                        }));
                        refresh().await;
                        if !remove && let Some(window) = web_sys::window() {
                            let update = wasm_bindgen::closure::Closure::once_into_js(move || {
                                if g == notes_panel::generation() {
                                    spawn_local(refresh());
                                }
                            });
                            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                                update.unchecked_ref(),
                                2000,
                            );
                        }
                    }
                    Err(error) => message.set_text_content(Some(&error)),
                }
            });
        });
    }
    on(element("phones-enable").as_ref(), "change", |_| {
        let enabled = input("phones-enable").checked();
        let g = notes_panel::generation();
        spawn_local(async move {
            invoke("phones_set_enabled", json!({"enabled":enabled}), g).await;
        });
    });
    on(element("phones-retry").as_ref(), "click", |_| {
        let g = notes_panel::generation();
        spawn_local(async move {
            invoke("phones_set_enabled", json!({"enabled":true}), g).await;
        });
    });
    on(element("phones-private-allow").as_ref(), "click", |_| {
        let button = element("phones-private-allow");
        if button.has_attribute("disabled") {
            return;
        }
        let _ = button.set_attribute("disabled", "");
        let message = element("phones-private-result");
        message.set_text_content(Some("Approve the Windows prompt to continue."));
        let generation = notes_panel::generation();
        spawn_local(async move {
            let result = call("phones_allow_private_network", json!({})).await;
            let _ = button.remove_attribute("disabled");
            if generation == notes_panel::generation() {
                message.set_text_content(Some(match &result {
                    Ok(_) => "Private-network permission granted. Show a pairing QR code to continue.",
                    Err(error) => error,
                }));
            }
        });
    });
    on(element("phones-refresh").as_ref(), "click", |_| {
        spawn_local(refresh());
    });
    on(element("phones-revocations").as_ref(), "click", |_| {
        let g = notes_panel::generation();
        spawn_local(async move {
            invoke("phones_refresh_revocations", json!({}), g).await;
        });
    });
    on(element("phones-close-qr").as_ref(), "click", |_| {
        qr_dialog().close();
    });
    for id in ["phones-offer", "phones-new-qr"] {
        on(element(id).as_ref(), "click", |_| {
            let profile = element("phones-profile")
                .dyn_into::<HtmlSelectElement>()
                .unwrap()
                .value();
            let g = notes_panel::generation();
            if element("phones-offer").has_attribute("aria-busy") {
                return;
            }
            let _ = element("phones-offer").set_attribute("aria-busy", "true");
            let previous = element("phones-qr").get_attribute("data-offer");
            clear_qr();
            pairing_status("Creating a pairing QR code…");
            spawn_local(async move {
                let result = call(
                    "phones_create_offer",
                    json!({"profile":profile, "previous":previous}),
                )
                .await;
                let _ = element("phones-offer").remove_attribute("aria-busy");
                if g != notes_panel::generation() {
                    return;
                }
                match result.and_then(|v| {
                    serde_wasm_bindgen::from_value::<Value>(v).map_err(|e| e.to_string())
                }) {
                    Ok(v) => {
                        if let (Some(image), Some(code), Some(offer), Some(expires)) = (
                            v["image"].as_str(),
                            v["code"].as_str(),
                            v["offer"].as_str(),
                            v["expires_ms"].as_f64(),
                        ) && image.starts_with("data:image/svg+xml;base64,")
                            && element("phones-qr-image")
                                .set_attribute("src", image)
                                .is_ok()
                        {
                            input("phones-code").set_value(code);
                            let _ = element("phones-qr").set_attribute("data-offer", offer);
                            if qr_dialog().show_modal().is_err() {
                                clear_qr();
                                pairing_status("Could not open the QR code. Try again.");
                                return;
                            }
                            pairing_status("");
                            watch_pairing(g, code.to_owned(), offer.to_owned(), expires);
                            let expiry_code = code.to_owned();
                            let delay =
                                (expires - js_sys::Date::now()).clamp(0.0, 120_000.0) as i32;
                            let expiry = wasm_bindgen::closure::Closure::once_into_js(move || {
                                if input("phones-code").value() == expiry_code {
                                    clear_qr();
                                    pairing_status("This QR code expired. Show a new one to pair.");
                                }
                            });
                            if let Some(window) = web_sys::window() {
                                let _ = window
                                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                                        expiry.unchecked_ref(),
                                        delay,
                                    );
                            }
                        } else {
                            pairing_status("Could not display the QR code. Try again.");
                        }
                    }
                    Err(e) => pairing_status(&e),
                }
            });
        });
    }
    on(element("phones-save-policy").as_ref(), "click", |_| {
        let package = input("phones-android-package").value();
        let signer = input("phones-android-signer").value();
        let team = input("phones-apple-team").value();
        let bundle = input("phones-apple-bundle").value();
        let category = input("phones-apple-category").value();
        let android = if package.trim().is_empty() {
            vec![]
        } else {
            vec![json!({"package":package.trim(),"signers":[signer.trim()]})]
        };
        let apple = if team.trim().is_empty() {
            vec![]
        } else {
            vec![json!({"team_id":team.trim(),"bundle_id":bundle.trim()})]
        };
        let categories: Vec<u32> = match category.trim() {
            "" => vec![],
            s => match s.parse() {
                Ok(c) => vec![c],
                Err(_) => {
                    status("Enter a whole number for the App Attest category.");
                    return;
                }
            },
        };
        let settings = json!({"enabled":input("phones-enable").checked(),"android_apps":android,"apple_apps":apple,"apple_categories":categories,"apple_development":input("phones-apple-development").checked()});
        let g = notes_panel::generation();
        spawn_local(async move {
            invoke("phones_set_settings", json!({"settings":settings}), g).await;
        });
    });
    on(element("phones-confirm-cancel").as_ref(), "click", |_| {
        element("phones-confirm")
            .dyn_into::<HtmlDialogElement>()
            .unwrap()
            .close();
    });
    on(element("phones-confirm-allow").as_ref(), "click", |_| {
        let dialog = element("phones-confirm");
        let command = dialog.get_attribute("data-command").unwrap_or_default();
        let args = dialog
            .get_attribute("data-args")
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());
        dialog.dyn_into::<HtmlDialogElement>().unwrap().close();
        if let Some(args) = args {
            let g = notes_panel::generation();
            spawn_local(async move {
                invoke(
                    if command == "phones_sensitive" {
                        "phones_sensitive"
                    } else {
                        "phones_remove"
                    },
                    args,
                    g,
                )
                .await;
            });
        }
    });
}
