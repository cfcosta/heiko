//! Android entry point driven by Rune's native host (`dev.rune.RuneActivity` /
//! `dev.cfcosta.heiko.HeikoActivity`), with JNI bridges to Heiko's CameraX QR
//! viewfinder (`HeikoScanner` / `HeikoViewfinder`) and Android notifications
//! (`HeikoNotices`).

use std::{
    path::PathBuf,
    sync::{
        Arc,
        Mutex,
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use heiko_ui_state::remote::Platform;
use jni::{
    Env,
    EnvUnowned,
    JavaVM,
    errors::{Error, ThrowRuntimeExAndDefault},
    objects::{
        Global,
        JByteArray,
        JByteBuffer,
        JClass,
        JObject,
        JString,
        JValue,
    },
    sys::{JNI_TRUE, jboolean, jint},
};

use crate::qr::{self, Frame};

static JAVA_VM: OnceLock<JavaVM> = OnceLock::new();
static FILES_DIR: OnceLock<PathBuf> = OnceLock::new();
static SCANNER_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();
static NOTICES_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();
static CLIENT_ROOT: AtomicBool = AtomicBool::new(false);
static ACTIVITY: Mutex<Option<Global<JObject<'static>>>> = Mutex::new(None);

rune::android_main!(start);

/// Called by Rune's `RuneView.nativeInit()` once `JNI_OnLoad` has registered
/// Rune's surface bridge and `HeikoActivity.onCreate()` has called
/// `nativeAttach`.
fn start() {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("heiko"),
    );

    let Some(dir) = FILES_DIR.get().cloned() else {
        log::error!(
            "heiko: Android filesDir unavailable; refusing to use shared storage"
        );
        return;
    };

    let platform = Platform {
        dir,
        scan: Arc::new(scan),
        name: device_name(),
    };
    let app = if CLIENT_ROOT.load(Ordering::Acquire) {
        match crate::android_client::load(read_client_asset) {
            Ok((archive, digest)) => {
                crate::rune_phone::phone_app_with_client_bundle(
                    platform, &archive, &digest,
                )
            }
            Err(error) => {
                log::error!(
                    "heiko: cannot read the optional client root: {error}"
                );
                crate::rune_phone::phone_app_with_client_bundle(
                    platform,
                    &[],
                    "",
                )
            }
        }
    } else {
        log::info!("heiko: phone client startup mode=native");
        crate::rune_phone::phone_app(platform)
    };
    match app {
        Ok(app) => app.run(),
        Err(error) => log::error!("heiko: could not start phone app: {error}"),
    }
}

/// Called by `HeikoActivity.onCreate()` before `super.onCreate()` so Rust has
/// the `JavaVM`, private app `filesDir`, `Activity`, and pre-resolved Java
/// classes ready before `start()` runs.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_cfcosta_heiko_HeikoActivity_nativeAttach<
    'caller,
>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    activity: JObject<'caller>,
    files_dir: JString<'caller>,
    client_root: jboolean,
) {
    CLIENT_ROOT.store(client_root == JNI_TRUE, Ordering::Release);
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            if let Ok(vm) = env.get_java_vm() {
                let _ = JAVA_VM.set(vm);
            }
            let dir = files_dir.to_string();
            if !dir.is_empty() {
                let _ = FILES_DIR.set(PathBuf::from(dir));
            }
            if let Ok(global) = env.new_global_ref(&activity) {
                *ACTIVITY.lock().expect("activity lock") = Some(global);
            }
            if SCANNER_CLASS.get().is_none()
                && let Ok(cls) = env
                    .find_class(jni::jni_str!("dev/cfcosta/heiko/HeikoScanner"))
                && let Ok(global) = env.new_global_ref(&cls)
            {
                let _ = SCANNER_CLASS.set(global);
            }
            if NOTICES_CLASS.get().is_none()
                && let Ok(cls) = env
                    .find_class(jni::jni_str!("dev/cfcosta/heiko/HeikoNotices"))
                && let Ok(global) = env.new_global_ref(&cls)
            {
                let _ = NOTICES_CLASS.set(global);
            }
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>();
}

/// Called by `HeikoActivity.onDestroy()` to release the cached `Activity` ref.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_cfcosta_heiko_HeikoActivity_nativeDetach<
    'caller,
>(
    _env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    *ACTIVITY.lock().expect("activity lock") = None;
}

fn with_env<T>(
    f: impl FnOnce(&mut Env<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let vm = JAVA_VM
        .get()
        .ok_or_else(|| "Android JavaVM not attached".to_owned())?;
    vm.attach_current_thread(|env| -> jni::errors::Result<Result<T, String>> {
        Ok(f(env))
    })
    .map_err(|e| format!("JNI attach failed: {e}"))?
}

fn jstring_to_string(env: &mut Env<'_>, obj: &JObject<'_>) -> String {
    let jstr = unsafe { JString::from_raw(env, obj.as_raw()) };
    let out = jstr.to_string();
    std::mem::forget(jstr);
    out
}

fn current_activity<'local>(
    env: &mut Env<'local>,
) -> Result<JObject<'local>, String> {
    let guard = ACTIVITY.lock().expect("activity lock");
    let global = guard
        .as_ref()
        .ok_or_else(|| "Android activity not available".to_owned())?;
    env.new_local_ref(global.as_obj())
        .map_err(|e| e.to_string())
}

fn read_client_asset(path: &str, limit: usize) -> Result<Vec<u8>, String> {
    with_env(|env| {
        let activity = current_activity(env)?;
        let name =
            JString::from_str(env, path).map_err(|error| error.to_string())?;
        let bytes = env
            .call_method(
                &activity,
                jni::jni_str!("readHeikoClientAsset"),
                jni::jni_sig!("(Ljava/lang/String;I)[B"),
                &[JValue::Object(&name), JValue::Int(limit as jint)],
            )
            .and_then(|value| value.l())
            .map_err(|error| match env.exception_catch() {
                Err(Error::CaughtJavaException { msg, .. }) => msg,
                _ => error.to_string(),
            })?;
        let bytes = JByteArray::cast_local(env, bytes)
            .map_err(|error| error.to_string())?;
        env.convert_byte_array(&bytes)
            .map_err(|error| error.to_string())
    })
}

/// Opens heiko's viewfinder and waits for the computer's pairing code in it.
/// Blocks until the viewfinder closes.
fn scan() -> Result<Option<String>, String> {
    with_env(|env| {
        let activity = current_activity(env)?;
        let class = SCANNER_CLASS
            .get()
            .ok_or_else(|| "HeikoScanner class not loaded".to_owned())?;
        let code = env
            .call_static_method(
                class,
                jni::jni_str!("scan"),
                jni::jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                &[JValue::Object(&activity)],
            )
            .and_then(|value| value.l())
            .map_err(|error| match env.exception_catch() {
                Err(Error::CaughtJavaException { msg, .. }) => msg,
                _ => format!("The camera did not open: {error}"),
            })?;
        Ok((!code.is_null()).then(|| jstring_to_string(env, &code)))
    })
}

/// `HeikoViewfinder.decode`: the pairing code in a camera frame's luminance,
/// or null. Called on CameraX's analysis thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_cfcosta_heiko_HeikoViewfinder_decode<
    'caller,
>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    luma: JByteBuffer<'caller>,
    width: jint,
    height: jint,
    stride: jint,
) -> JObject<'caller> {
    env.with_env(|env| -> jni::errors::Result<JObject<'caller>> {
        let address = env.get_direct_buffer_address(&luma)?;
        let len = env.get_direct_buffer_capacity(&luma)?;
        // SAFETY: a direct buffer's memory; the viewfinder closes the frame
        // it belongs to only once this returns.
        let luma = unsafe { std::slice::from_raw_parts(address, len) };
        let size = |n: jint| usize::try_from(n).unwrap_or(0);
        let code = Frame::new(luma, size(width), size(height), size(stride))
            .and_then(qr::pairing_code);
        Ok(match code {
            Some(code) => JString::from_str(env, code)?.into(),
            None => JObject::null(),
        })
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Shows an Android notification for `agent` via `HeikoNotices.show`.
#[allow(dead_code)]
pub(crate) fn show_notice(
    tag: &str,
    agent: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    with_env(|env| {
        let activity = current_activity(env)?;
        let class = NOTICES_CLASS
            .get()
            .ok_or_else(|| "HeikoNotices class not loaded".to_owned())?;
        let tag = JString::from_str(env, tag).map_err(|e| e.to_string())?;
        let agent = JString::from_str(env, agent).map_err(|e| e.to_string())?;
        let title = JString::from_str(env, title).map_err(|e| e.to_string())?;
        let body = JString::from_str(env, body).map_err(|e| e.to_string())?;
        env.call_static_method(
            class,
            jni::jni_str!("show"),
            jni::jni_sig!(
                "(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;\
                 Ljava/lang/String;Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&activity),
                JValue::Object(&tag),
                JValue::Object(&agent),
                JValue::Object(&title),
                JValue::Object(&body),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// The name the person gave this phone, or its model when Android has none.
fn device_name() -> String {
    let found = with_env(|env| {
        let class = SCANNER_CLASS
            .get()
            .ok_or_else(|| "HeikoScanner class not loaded".to_owned())?;
        let name = env
            .call_static_method(
                class,
                jni::jni_str!("deviceName"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )
            .and_then(|value| value.l())
            .map_err(|e| e.to_string())?;
        Ok((!name.is_null()).then(|| jstring_to_string(env, &name)))
    });
    match found {
        Ok(Some(name)) if !name.trim().is_empty() => name,
        _ => "Phone".into(),
    }
}
