//! In-process model center. The window owns a Controller; asynchronous
//! operations return independent snapshots, never references into UI state.
use super::{connections, downloads::Downloads};
pub(super) use crate::{config::Transport, models::Model};
use std::{future::Future, sync::Arc};
use tokio::{runtime::Handle, task::JoinHandle};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Bamboo,
    Compatible,
    OnDevice,
    Local,
    Acp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Auth {
    #[default]
    None,
    Keychain,
    Env,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Status {
    Ready,
    #[default]
    Configured,
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Connection {
    pub kind: Kind,
    pub base_url: String,
    pub model: String,
    pub pinned: Option<String>,
    pub vision: bool,
    pub vision_model: Option<String>,
    pub endpoint: bool,
    pub transport: Transport,
    pub status: Status,
    pub acp_available: bool,
    pub auth: Auth,
}

impl Connection {
    pub fn input(&self) -> Input {
        Input {
            kind: self.kind,
            base_url: self.base_url.clone(),
            model: if self.kind == Kind::Bamboo {
                self.pinned.clone().unwrap_or_default()
            } else {
                self.model.clone()
            },
            vision: self.vision,
            endpoint: self.endpoint,
            transport: self.transport,
            auth: self.auth,
            key: String::new(),
        }
    }
}

// Contains an optional transient key. Never derive Debug or persist the form.
#[derive(Clone, Default)]
pub(super) struct Input {
    pub kind: Kind,
    pub base_url: String,
    pub model: String,
    pub vision: bool,
    pub endpoint: bool,
    pub transport: Transport,
    pub auth: Auth,
    pub key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Download,
    Verify,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobState {
    Running,
    Done,
    Cancelled,
    Failed(Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Job {
    pub id: String,
    pub action: Action,
    pub total: u64,
    pub bytes: u64,
    pub state: JobState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Catalog {
    pub root: String,
    pub models: Vec<Model>,
    pub job: Option<Job>,
}

// UI errors must never contain provider data, user input, file paths or keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Invalid,
    Connection,
    LocalUnavailable,
    Credential,
    Config,
    Save,
    Acp,
    Storage,
    Job,
    InsufficientSpace,
    ConcurrentPull,
    Checksum,
    Download,
    Verify,
}

impl Error {
    pub fn message(self, zh: bool) -> &'static str {
        let (cn, en) = match self {
            Self::Invalid => (
                "请检查接口地址和模型 ID。远程地址须使用 HTTPS。",
                "Check the URL and model ID. Remote endpoints require HTTPS.",
            ),
            Self::Connection => (
                "连接失败，请检查地址、响应方式、模型 ID 和密钥。",
                "Connection failed. Check the URL, response format, model ID and key.",
            ),
            #[cfg(target_os = "linux")]
            Self::LocalUnavailable => (
                "Linux 请通过 HTTP 连接本机模型服务。",
                "Connect to a local model server over HTTP on Linux.",
            ),
            #[cfg(not(target_os = "linux"))]
            Self::LocalUnavailable => (
                "模型不可用，请检查外置磁盘和本地推理环境。",
                "Model unavailable. Check the storage drive and local runtime.",
            ),
            #[cfg(target_os = "linux")]
            Self::Credential => (
                "请检查密钥，确认已安装 secret-tool 并解锁系统密钥环。",
                "Check the key, install secret-tool and unlock the keyring.",
            ),
            #[cfg(not(target_os = "linux"))]
            Self::Credential => (
                "密钥不可用，请重新填写并检查系统凭据权限。",
                "Enter a valid key and check credential store access.",
            ),
            Self::Config => (
                "无法读取 Nova 配置，请检查 config.toml。",
                "Cannot read Nova settings. Check config.toml.",
            ),
            Self::Save => (
                "保存失败，请检查配置文件权限。",
                "Could not save. Check file permissions.",
            ),
            Self::Acp => ("尚未配置 ACP 代理。", "No ACP agent configured."),
            Self::Storage => (
                "模型目录不可用，请检查外置磁盘是否已连接。",
                "Storage unavailable. Check the external drive.",
            ),
            Self::Job => (
                "无法启动任务，请刷新后重试。",
                "Could not start this job. Refresh and retry.",
            ),
            Self::InsufficientSpace => ("可用空间不足。", "Not enough disk space."),
            Self::ConcurrentPull => ("其他任务正在下载。", "Another download is active."),
            Self::Checksum => ("文件校验失败。", "Checksum mismatch."),
            Self::Download => (
                "下载失败，可重试续传。",
                "Download failed. Retry to resume.",
            ),
            Self::Verify => (
                "校验失败，请检查文件。",
                "Verification failed. Check the files.",
            ),
        };
        if zh {
            cn
        } else {
            en
        }
    }
}

#[derive(Clone)]
pub(super) struct Controller {
    handle: Handle,
    downloads: Arc<Downloads>,
}

impl Controller {
    pub fn new(handle: Handle) -> Self {
        Self {
            handle,
            downloads: Arc::default(),
        }
    }

    pub fn spawn<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> JoinHandle<T> {
        self.handle.spawn(future)
    }

    pub fn current(&self) -> impl Future<Output = Result<Connection, Error>> + Send + 'static {
        connections::current()
    }

    pub fn save(
        &self,
        input: Input,
    ) -> impl Future<Output = Result<Connection, Error>> + Send + 'static {
        connections::save(input)
    }

    pub fn list(
        &self,
        input: Input,
    ) -> impl Future<Output = Result<Vec<String>, Error>> + Send + 'static {
        connections::list(input)
    }

    pub fn test(
        &self,
        input: Input,
    ) -> impl Future<Output = Result<Connection, Error>> + Send + 'static {
        connections::test(input)
    }

    pub fn catalog(&self) -> impl Future<Output = Result<Catalog, Error>> + Send + 'static {
        let downloads = self.downloads.clone();
        async move {
            tokio::task::spawn_blocking(move || downloads.catalog())
                .await
                .map_err(|_| Error::Storage)?
        }
    }

    pub fn progress(&self) -> Option<Job> {
        self.downloads.progress()
    }

    pub fn job(&self, id: &str, action: Action) -> Result<(), Error> {
        self.downloads.start(id, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_bamboo_keeps_follow_default_and_explicit_pin_distinct() {
        let mut state = Connection {
            model: "resolved".into(),
            ..Default::default()
        };
        assert_eq!(state.input().model, "");
        state.pinned = Some("pinned".into());
        assert_eq!(state.input().model, "pinned");
    }

    #[tokio::test]
    async fn background_requests_own_their_inputs_and_reject_invalid_actions() {
        let controller = Controller::new(Handle::current());
        let form = Input {
            kind: Kind::Local,
            ..Default::default()
        };
        let list = controller.spawn(controller.list(form.clone()));
        let test = controller.spawn(controller.test(form));
        assert_eq!(
            controller.job("../whisper", Action::Download),
            Err(Error::Job)
        );
        drop(controller);
        assert_eq!(list.await.unwrap(), Err(Error::Invalid));
        assert_eq!(test.await.unwrap(), Err(Error::Invalid));
    }
}
