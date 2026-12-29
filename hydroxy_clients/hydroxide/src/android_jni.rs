#![cfg(target_os = "android")]

//! Direct Rust ↔ Kotlin JNI bridge for Android Storage Access Framework (SAF) and
//! storage permissions on `HydroxideActivity` (subclass of `dev.rune.RuneActivity`).
//!
//! Eliminates the entire `flutter_rust_bridge` -> Dart -> `MethodChannel` -> Kotlin
//! bounce chain from the legacy Flutter app: `hydroxy_storage_io::android_saf` calls
//! straight into Kotlin's `HydroxideActivity` static helpers over JNI and receives
//! detached Unix file descriptors (`ParcelFileDescriptor.detachFd()`).
//!
//! Important Android detail: `HydroxideActivity` is cached as a JNI `Global<JClass<'static>>`
//! during `nativeRegisterJvm` on the UI thread so background Tokio worker threads never call
//! `FindClass` against the bootstrap ClassLoader.

use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

use hydroxy_storage_io::android_saf::{SAFDirEntry, SAFFileOpener, register_saf_file_opener};
use hydroxy_ui_core::HydroxyBackend;
use hydroxy_ui::state::{AndroidStorageBridge, AndroidStorageRootsInfo, SafSelection};
use jni::errors::Result as JniResult;
use jni::objects::{JClass, JString, JValue};
use jni::refs::Global;
use jni::signature::MethodSignature;
use jni::strings::JNIStr;
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jint};
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};

use crate::engine_backend::DirectEngineBackend;

static JAVA_VM: OnceLock<JavaVM> = OnceLock::new();
static ACTIVITY_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();
static ACTIVE_SAF_TREE: RwLock<Option<String>> = RwLock::new(None);

#[inline]
fn jbool(v: bool) -> jboolean {
    if v { JNI_TRUE } else { JNI_FALSE }
}

/// Called from Kotlin (`HydroxideActivity.onCreate`) before `RuneView` starts.
/// Caches both the `JavaVM` handle and a global reference to `HydroxideActivity`'s `JClass`
/// so native engine worker threads can invoke static Kotlin helpers without `FindClass`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_gitlab_ForTheCommunity_hydroxy_1torrent_HydroxideActivity_nativeRegisterJvm<
    'caller,
>(
    mut unowned_env: EnvUnowned<'caller>,
    class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> JniResult<()> {
        let vm = env.get_java_vm()?;
        let _ = JAVA_VM.set(vm);
        let global_cls = env.new_global_ref(&class)?;
        let _ = ACTIVITY_CLASS.set(global_cls);
        Ok(())
    });
    let _ = outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

fn with_env<T>(
    f: impl FnOnce(&mut Env<'_>, &Global<JClass<'static>>) -> JniResult<T>,
) -> Result<T, String> {
    let vm = JAVA_VM
        .get()
        .ok_or_else(|| "Android JavaVM not registered yet".to_string())?;
    let cls = ACTIVITY_CLASS
        .get()
        .ok_or_else(|| "Android HydroxideActivity class ref not registered yet".to_string())?;
    vm.attach_current_thread(|env| f(env, cls))
        .map_err(|e| e.to_string())
}

fn call_static_bool(
    method: &JNIStr,
    sig: MethodSignature<'_, '_>,
    args: &[JValue<'_>],
) -> bool {
    with_env(|env, cls| env.call_static_method(cls, method, sig, args)?.z()).unwrap_or(false)
}

fn call_static_string(
    method: &JNIStr,
    sig: MethodSignature<'_, '_>,
    args: &[JValue<'_>],
) -> Option<String> {
    with_env(|env, cls| {
        let obj = env.call_static_method(cls, method, sig, args)?.l()?;
        if obj.is_null() {
            return Ok(None);
        }
        let jstr = env.cast_local::<JString>(obj)?;
        Ok(Some(jstr.try_to_string(env)?))
    })
    .ok()
    .flatten()
}

pub struct JniSafFileOpener;

impl JniSafFileOpener {
    fn active_tree_uri() -> io::Result<String> {
        ACTIVE_SAF_TREE
            .read()
            .map_err(|_| io::Error::other("SAF tree lock poisoned"))?
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotConnected,
                    "No Android SAF tree URI configured",
                )
            })
    }
}

impl SAFFileOpener for JniSafFileOpener {
    fn open_file(
        &self,
        relative_path: &str,
        write: bool,
        create: bool,
        truncate: bool,
    ) -> io::Result<File> {
        let tree_uri = Self::active_tree_uri()?;
        let fd: jint = with_env(|env, cls| {
            let j_tree = JString::from_str(env, &tree_uri)?;
            let j_rel = JString::from_str(env, relative_path)?;
            env.call_static_method(
                cls,
                jni_str!("jniOpenSafFile"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;ZZZ)I"),
                &[
                    JValue::from(&j_tree),
                    JValue::from(&j_rel),
                    JValue::Bool(jbool(write)),
                    JValue::Bool(jbool(create)),
                    JValue::Bool(jbool(truncate)),
                ],
            )?
            .i()
        })
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;

        if fd < 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Android jniOpenSafFile returned invalid fd {fd} for '{relative_path}'"),
            ));
        }
        // SAFETY: Kotlin called ParcelFileDescriptor.detachFd(), transferring FD ownership to Rust.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn exists(&self, relative_path: &str) -> io::Result<bool> {
        let tree_uri = Self::active_tree_uri()?;
        with_env(|env, cls| {
            let j_tree = JString::from_str(env, &tree_uri)?;
            let j_rel = JString::from_str(env, relative_path)?;
            env.call_static_method(
                cls,
                jni_str!("jniSafExists"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::from(&j_tree), JValue::from(&j_rel)],
            )?
            .z()
        })
        .map_err(io::Error::other)
    }

    fn mkdirs(&self, relative_path: &str) -> io::Result<()> {
        let tree_uri = Self::active_tree_uri()?;
        let ok = with_env(|env, cls| {
            let j_tree = JString::from_str(env, &tree_uri)?;
            let j_rel = JString::from_str(env, relative_path)?;
            env.call_static_method(
                cls,
                jni_str!("jniSafMkdirs"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::from(&j_tree), JValue::from(&j_rel)],
            )?
            .z()
        })
        .map_err(io::Error::other)?;
        if ok {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Failed to create SAF directory '{relative_path}'"),
            ))
        }
    }

    fn list_dir(&self, relative_path: &str) -> io::Result<Vec<SAFDirEntry>> {
        let tree_uri = Self::active_tree_uri()?;
        // Encoded as newline-separated `D|<name>` / `F|<name>` lines to keep JNI compact.
        let encoded = with_env(|env, cls| {
            let j_tree = JString::from_str(env, &tree_uri)?;
            let j_rel = JString::from_str(env, relative_path)?;
            let obj = env
                .call_static_method(
                    cls,
                    jni_str!("jniSafListDir"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::from(&j_tree), JValue::from(&j_rel)],
                )?
                .l()?;
            if obj.is_null() {
                return Ok(String::new());
            }
            let jstr = env.cast_local::<JString>(obj)?;
            jstr.try_to_string(env)
        })
        .map_err(io::Error::other)?;

        let mut entries = Vec::new();
        for line in encoded.lines() {
            if let Some((kind, name)) = line.split_once('|')
                && !name.is_empty()
            {
                entries.push(SAFDirEntry {
                    name: name.to_string(),
                    is_dir: kind == "D",
                });
            }
        }
        Ok(entries)
    }

    fn delete(&self, relative_path: &str) -> io::Result<bool> {
        let tree_uri = Self::active_tree_uri()?;
        with_env(|env, cls| {
            let j_tree = JString::from_str(env, &tree_uri)?;
            let j_rel = JString::from_str(env, relative_path)?;
            env.call_static_method(
                cls,
                jni_str!("jniSafDelete"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::from(&j_tree), JValue::from(&j_rel)],
            )?
            .z()
        })
        .map_err(io::Error::other)
    }
}

pub struct JniAndroidStorageBridge;

impl JniAndroidStorageBridge {
    pub fn load_saved_bootstrap() -> Option<(String, Option<String>, Option<String>)> {
        let raw = call_static_string(
            jni_str!("jniLoadSavedStorageConfig"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?;
        let mut parts = raw.split('\n');
        let internal = parts.next()?.trim().to_string();
        if internal.is_empty() {
            return None;
        }
        let external = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let saf_uri = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        Some((internal, external, saf_uri))
    }

    pub fn install_saf_uri(saf_tree_uri: Option<String>) {
        if let Ok(mut guard) = ACTIVE_SAF_TREE.write() {
            *guard = saf_tree_uri.filter(|s| !s.trim().is_empty());
        }
        register_saf_file_opener(Arc::new(JniSafFileOpener));
    }
}

impl AndroidStorageBridge for JniAndroidStorageBridge {
    fn has_all_files_access(&self) -> bool {
        call_static_bool(jni_str!("jniHasAllFilesAccess"), jni_sig!("()Z"), &[])
    }

    fn request_all_files_access(&self) -> bool {
        call_static_bool(
            jni_str!("jniRequestAllFilesAccessBlocking"),
            jni_sig!("()Z"),
            &[],
        )
    }

    fn get_storage_roots(&self) -> AndroidStorageRootsInfo {
        let Some(raw) = call_static_string(
            jni_str!("jniGetStorageRoots"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        ) else {
            return AndroidStorageRootsInfo::default();
        };
        let mut info = AndroidStorageRootsInfo::default();
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let val = v.trim();
                if val.is_empty() {
                    continue;
                }
                match k.trim() {
                    "internal_root" => info.internal_root = Some(val.to_string()),
                    "sd_card_root" => info.sd_card_root = Some(val.to_string()),
                    "sd_card_root_writable" => info.sd_card_root_writable = val == "true",
                    "sd_card_app_root" => info.sd_card_app_root = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        info
    }

    fn pick_saf_tree(&self) -> Result<Option<SafSelection>, String> {
        let Some(raw) = call_static_string(
            jni_str!("jniPickSafTreeBlocking"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        ) else {
            return Ok(None);
        };
        if let Some((uri, name)) = raw.split_once('|') {
            Ok(Some(SafSelection {
                tree_uri: uri.trim().to_string(),
                display_name: name.trim().to_string(),
            }))
        } else {
            Ok(None)
        }
    }

    fn launch_engine(
        &self,
        internal_root: String,
        external_root: Option<String>,
        saf_tree_uri: Option<String>,
    ) -> Result<Arc<dyn HydroxyBackend>, String> {
        let _ = with_env(|env, cls| {
            let j_int = JString::from_str(env, &internal_root)?;
            let j_ext = JString::from_str(env, external_root.as_deref().unwrap_or(""))?;
            let j_saf = JString::from_str(env, saf_tree_uri.as_deref().unwrap_or(""))?;
            env.call_static_method(
                cls,
                jni_str!("jniSaveStorageConfig"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                &[
                    JValue::from(&j_int),
                    JValue::from(&j_ext),
                    JValue::from(&j_saf),
                ],
            )?;
            Ok(())
        });

        Self::install_saf_uri(saf_tree_uri);
        let dl_dir = PathBuf::from(&internal_root).join("downloads");
        let engine = DirectEngineBackend::start(
            Some(PathBuf::from(&internal_root)),
            Some(dl_dir),
            external_root.map(PathBuf::from),
        )?;
        Ok(engine)
    }
}
