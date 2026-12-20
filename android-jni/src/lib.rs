//! Ponte JNI do TVRemoteFree.
//!
//! Mesmo padrão do Recomp Save Sync: a interface Android continua em
//! Kotlin e o Rust entra via NDK, com a fronteira em JSON. Aqui a
//! sessão é um objeto de longa vida no Rust, identificado por um
//! número, porque a conexão SSAP e o soquete de botões precisam
//! continuar abertos entre um toque e outro.
//!
//! Lado Kotlin, em app.controletv.RustCore:
//! ```kotlin
//! object RustCore {
//!     init { System.loadLibrary("controletv") }
//!     @JvmStatic external fun nativeCreate(): Long
//!     @JvmStatic external fun nativeDestroy(id: Long)
//!     @JvmStatic external fun nativeCommand(id: Long, json: String): String?
//!     @JvmStatic external fun nativeVersion(): String?
//! }
//! ```
//!
//! Erros voltam como JSON {"ok": false, "error": "..."}. O perfil
//! release usa panic abort para encolher a biblioteca, então um
//! pânico no núcleo derruba o processo em vez de virar erro JSON:
//! o catch_unwind abaixo só protege builds de depuração.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use controle_tv_core::i18n;
use controle_tv_core::Session;
use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;

fn sessions() -> &'static Mutex<HashMap<u64, Arc<Session>>> {
    static SESSIONS: OnceLock<Mutex<HashMap<u64, Arc<Session>>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn session(id: u64) -> Option<Arc<Session>> {
    sessions().lock().ok()?.get(&id).cloned()
}

fn return_string(env: &JNIEnv, value: String) -> jstring {
    match env.new_string(value) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_app_controletv_RustCore_nativeCreate(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut mapa) = sessions().lock() {
        mapa.insert(id, Arc::new(Session::new()));
        id as jlong
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_app_controletv_RustCore_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    id: jlong,
) {
    if let Ok(mut mapa) = sessions().lock() {
        if let Some(session) = mapa.remove(&(id as u64)) {
            session.disconnect();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_app_controletv_RustCore_nativeCommand(
    mut env: JNIEnv,
    _class: JClass,
    id: jlong,
    json: JString,
) -> jstring {
    let entrada: String = match env.get_string(&json) {
        Ok(s) => s.into(),
        Err(_) => {
            return return_string(
                &env,
                serde_json::json!({"ok": false, "error": i18n::msg("jni_invalid_command")})
                    .to_string(),
            )
        }
    };
    let Some(session) = session(id as u64) else {
        return return_string(
            &env,
            serde_json::json!({"ok": false, "error": i18n::msg("jni_session_not_found")})
                .to_string(),
        );
    };
    let saida =
        std::panic::catch_unwind(move || session.command_json(&entrada)).unwrap_or_else(|_| {
            serde_json::json!({"ok": false, "error": i18n::msg("jni_internal_failure")}).to_string()
        });
    return_string(&env, saida)
}

#[no_mangle]
pub extern "system" fn Java_app_controletv_RustCore_nativeVersion(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    return_string(&env, controle_tv_core::VERSION.to_string())
}
