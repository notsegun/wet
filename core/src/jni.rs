#![cfg(target_os = "android")]

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jlong, jstring};
use jni::JNIEnv;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::broadcast;

use crate::{Engine, EngineEvent, SettingsPatch, StartOptions};

struct Handle {
    engine: Arc<Engine>,
    events: Mutex<broadcast::Receiver<EngineEvent>>,
}

fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("wet-core"),
        );
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("wet tokio runtime")
    })
}

#[derive(Serialize)]
struct Envelope<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn ok_json<T: Serialize>(env: &mut JNIEnv, val: T) -> jstring {
    let s = serde_json::to_string(&Envelope {
        ok: true,
        data: Some(val),
        error: None,
    })
    .unwrap_or_else(|_| r#"{"ok":false,"error":"serialization error"}"#.into());
    env.new_string(s)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn err_json(env: &mut JNIEnv, msg: impl ToString) -> jstring {
    let s = serde_json::to_string(&Envelope::<()> {
        ok: false,
        data: None,
        error: Some(msg.to_string()),
    })
    .unwrap_or_else(|_| r#"{"ok":false,"error":"internal error"}"#.into());
    env.new_string(s)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn jstr(env: &mut JNIEnv, s: JString) -> String {
    env.get_string(&s).map(|v| v.into()).unwrap_or_default()
}

unsafe fn from_handle<'a>(ptr: jlong) -> Option<&'a Handle> {
    if ptr == 0 {
        None
    } else {
        Some(&*(ptr as *const Handle))
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeStart(
    mut env: JNIEnv,
    _class: JClass,
    data_dir: JString,
    device_name: JString,
    destination_dir: JString,
) -> jlong {
    let data_dir = jstr(&mut env, data_dir);
    let device_name = jstr(&mut env, device_name);
    let destination_dir = jstr(&mut env, destination_dir);

    let res = runtime().block_on(Engine::start(StartOptions {
        data_dir: PathBuf::from(data_dir),
        device_name: if device_name.is_empty() {
            None
        } else {
            Some(device_name)
        },
        platform: "android".into(),
        port: crate::DEFAULT_PORT,
        discovery_port: None,
        default_destination_dir: if destination_dir.is_empty() {
            None
        } else {
            Some(PathBuf::from(destination_dir))
        },
    }));

    match res {
        Ok(engine) => {
            let events = engine.subscribe();
            let handle = Box::new(Handle {
                engine,
                events: Mutex::new(events),
            });
            Box::into_raw(handle) as jlong
        }
        Err(e) => {
            log::error!("wet engine start failed: {e:#}");
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeStop(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if handle == 0 {
        return;
    }
    let boxed = unsafe { Box::from_raw(handle as *mut Handle) };
    runtime().block_on(boxed.engine.shutdown());
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeSnapshot(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    ok_json(&mut env, h.engine.snapshot())
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeProbeNow(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if let Some(h) = unsafe { from_handle(handle) } {
        h.engine.probe_now();
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeWaitEvent(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    timeout_ms: jlong,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    let timeout = Duration::from_millis(timeout_ms.clamp(100, 30_000) as u64);
    let mut rx = match h.events.lock() {
        Ok(guard) => guard,
        Err(_) => return err_json(&mut env, "event lock poisoned"),
    };
    let res = runtime().block_on(async { tokio::time::timeout(timeout, rx.recv()).await });
    match res {
        Ok(Ok(ev)) => ok_json(&mut env, ev),
        Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
            ok_json(&mut env, EngineEvent::StateChanged)
        }
        Ok(Err(broadcast::error::RecvError::Closed)) => err_json(&mut env, "closed"),
        Err(_) => ok_json(&mut env, serde_json::Value::Null),
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeSendPaths(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    device_id: JString,
    paths_json: JString,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    let device_id = jstr(&mut env, device_id);
    let paths_raw = jstr(&mut env, paths_json);
    let paths: Vec<String> = match serde_json::from_str(&paths_raw) {
        Ok(p) => p,
        Err(e) => return err_json(&mut env, format!("invalid paths: {e}")),
    };
    match h.engine.send_paths(&device_id, paths) {
        Ok(id) => ok_json(&mut env, id),
        Err(e) => err_json(&mut env, format!("{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeRequestTrust(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    device_id: JString,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    let device_id = jstr(&mut env, device_id);
    match runtime().block_on(h.engine.request_trust(&device_id)) {
        Ok(prompt) => ok_json(&mut env, prompt),
        Err(e) => err_json(&mut env, format!("{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeRespondTrust(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    request_id: JString,
    approve: jboolean,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    let request_id = jstr(&mut env, request_id);
    match h.engine.respond_trust(&request_id, approve != 0) {
        Ok(()) => ok_json(&mut env, true),
        Err(e) => err_json(&mut env, format!("{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeForgetDevice(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    device_id: JString,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    let device_id = jstr(&mut env, device_id);
    match h.engine.forget_device(&device_id) {
        Ok(()) => ok_json(&mut env, true),
        Err(e) => err_json(&mut env, format!("{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeUpdateSettings(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    patch_json: JString,
) -> jstring {
    let Some(h) = (unsafe { from_handle(handle) }) else {
        return err_json(&mut env, "engine not running");
    };
    let raw = jstr(&mut env, patch_json);
    let patch: SettingsPatch = match serde_json::from_str(&raw) {
        Ok(p) => p,
        Err(e) => return err_json(&mut env, format!("invalid settings: {e}")),
    };
    match h.engine.update_settings(patch) {
        Ok(s) => ok_json(&mut env, s),
        Err(e) => err_json(&mut env, format!("{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeCancelTransfer(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    transfer_id: JString,
) {
    if let Some(h) = unsafe { from_handle(handle) } {
        let id = jstr(&mut env, transfer_id);
        h.engine.cancel_transfer(&id);
    }
}

#[no_mangle]
pub extern "system" fn Java_run_ntsn_wet_WetNative_nativeClearFinished(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if let Some(h) = unsafe { from_handle(handle) } {
        h.engine.clear_finished_transfers();
    }
}
