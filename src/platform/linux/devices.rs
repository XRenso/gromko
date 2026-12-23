//! The list of microphones and headphones from PipeWire. The sound library lists too much:
//! other programs, speakers as microphones, and our own microphone, which would loop the sound.

use super::mic::NODE;
use crate::{
    engine::{DeviceInfo, Devices, OWN_MIC},
    lang::tr,
};
use anyhow::{Context, Result, anyhow};
use pipewire::{
    context::ContextRc, core::PW_ID_CORE, main_loop::MainLoopRc, metadata::Metadata,
    types::ObjectType,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

/// PipeWire usually answers in a few milliseconds.
const PATIENCE: Duration = Duration::from_secs(2);

pub fn scan() -> Result<Devices> {
    let found = Rc::new(RefCell::new(Devices {
        own_mic: Some(DeviceInfo {
            id: OWN_MIC.to_owned(),
            name: "Gromko".to_owned(),
        }),
        ..Default::default()
    }));
    ask(&found).context(tr!("PipeWire does not answer"))?;
    Ok(found.take())
}

fn ask(found: &Rc<RefCell<Devices>>) -> Result<()> {
    pipewire::init();
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;

    // Metadata keeps the default devices. Its listeners must live until the end.
    let kept = Rc::new(RefCell::new(vec![]));
    let _objects = {
        let (found, kept, registry_in) = (found.clone(), kept.clone(), registry.clone());
        registry
            .add_listener_local()
            .global(move |object| {
                let Some(props) = object.props else { return };
                if object.type_ == ObjectType::Node {
                    let name = props.get("node.name").unwrap_or_default();
                    let device = DeviceInfo {
                        id: format!("pipewire:{name}"),
                        name: props.get("node.description").unwrap_or(name).to_owned(),
                    };
                    let mut found = found.borrow_mut();
                    match props.get("media.class") {
                        Some("Audio/Source") if name != NODE => found.inputs.push(device),
                        Some("Audio/Sink") => found.outputs.push(device),
                        _ => {}
                    }
                } else if object.type_ == ObjectType::Metadata
                    && props.get("metadata.name") == Some("default")
                    && let Ok(metadata) = registry_in.bind::<Metadata, _>(object)
                {
                    let found = found.clone();
                    let listener = metadata
                        .add_listener_local()
                        .property(move |_, key, _, value| {
                            let id = value.and_then(default_id);
                            match key {
                                Some("default.audio.source") => {
                                    found.borrow_mut().default_input = id;
                                }
                                Some("default.audio.sink") => {
                                    found.borrow_mut().default_output = id;
                                }
                                _ => {}
                            }
                            0
                        })
                        .register();
                    kept.borrow_mut().push((metadata, listener));
                }
            })
            .register()
    };

    // Two rounds: the first answer comes after all objects, the second one after the metadata.
    let rounds = Rc::new(RefCell::new(0));
    let _answers = {
        let (rounds, core_in, main_loop) = (rounds.clone(), core.clone(), main_loop.clone());
        core.add_listener_local()
            .done(move |id, _| {
                if id == PW_ID_CORE {
                    *rounds.borrow_mut() += 1;
                    if *rounds.borrow() == 2 || core_in.sync(0).is_err() {
                        main_loop.quit();
                    }
                }
            })
            .register()
    };
    core.sync(0)?;
    let timer = {
        let quit = main_loop.clone();
        main_loop.loop_().add_timer(move |_| quit.quit())
    };
    let _ = timer.update_timer(Some(PATIENCE), None);
    main_loop.run();
    kept.borrow_mut().clear();
    match *rounds.borrow() {
        2 => Ok(()),
        _ => Err(anyhow!("timeout")),
    }
}

/// The value looks like `{"name":"alsa_input.usb-Mic"}`.
fn default_id(value: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(value).ok()?;
    Some(format!("pipewire:{}", value.get("name")?.as_str()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_device_is_understood() {
        let value = r#"{ "name": "alsa_input.usb-Mic" }"#;
        assert_eq!(default_id(value).unwrap(), "pipewire:alsa_input.usb-Mic");
        assert_eq!(default_id("null"), None);
    }
}
