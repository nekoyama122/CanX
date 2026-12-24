use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

const MAX_HISTORY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtySessionInfo {
    pub id: String,
    pub title: String,
    pub alive: bool,
}

#[derive(Debug, Clone, Serialize)]
struct PtyOutputPayload {
    session_id: String,
    data: String,
}

#[derive(Debug, Clone, Serialize)]
struct PtyExitPayload {
    session_id: String,
}

struct PtySession {
    id: String,
    title: String,
    alive: bool,
    writer: Option<Box<dyn Write + Send>>,
    master: Option<Box<dyn MasterPty + Send>>,
    history: VecDeque<u8>,
}

impl PtySession {
    fn append_history(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.history.len() >= MAX_HISTORY_BYTES {
                self.history.pop_front();
            }
            self.history.push_back(b);
        }
    }

    fn history_string(&self) -> String {
        let slice: Vec<u8> = self.history.iter().copied().collect();
        String::from_utf8_lossy(&slice).to_string()
    }
}

pub struct PtyManager {
    sessions: Mutex<HashMap<String, PtySession>>,
    order: Mutex<Vec<String>>,
    seq: Mutex<u64>,
}

impl PtyManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            seq: Mutex::new(0),
        }
    }

    pub fn list(&self) -> Vec<PtySessionInfo> {
        let order = self.order.lock();
        let sessions = self.sessions.lock();
        order
            .iter()
            .filter_map(|id| sessions.get(id))
            .map(|s| PtySessionInfo {
                id: s.id.clone(),
                title: s.title.clone(),
                alive: s.alive,
            })
            .collect()
    }

    pub fn history(&self, session_id: &str) -> String {
        let sessions = self.sessions.lock();
        sessions
            .get(session_id)
            .map(|s| s.history_string())
            .unwrap_or_default()
    }

    pub fn create(
        self: &Arc<Self>,
        app: AppHandle,
        cwd: &Path,
        mcp_url: &str,
        title: Option<String>,
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<PtySessionInfo> {
        let num = {
            let mut seq = self.seq.lock();
            *seq += 1;
            *seq
        };
        let session_id = format!("term_{}", num);
        let title = title.unwrap_or_else(|| format!("终端 {}", num));

        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows: rows.max(10),
            cols: cols.max(40),
            pixel_width: 0,
            pixel_height: 0,
        })?;

        #[cfg(target_os = "windows")]
        let mut cmd = CommandBuilder::new("powershell.exe");
        #[cfg(target_os = "windows")]
        cmd.arg("-NoLogo");

        #[cfg(not(target_os = "windows"))]
        let mut cmd = CommandBuilder::new("bash");

        cmd.cwd(cwd);
        cmd.env("CANX_MCP_URL", mcp_url);
        cmd.env("CANX_PROJECT_DIR", cwd.to_string_lossy().to_string());

        let _child = pair.slave.spawn_command(cmd)?;
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let info = PtySessionInfo {
            id: session_id.clone(),
            title: title.clone(),
            alive: true,
        };

        {
            let mut sessions = self.sessions.lock();
            sessions.insert(
                session_id.clone(),
                PtySession {
                    id: session_id.clone(),
                    title,
                    alive: true,
                    writer: Some(writer),
                    master: Some(pair.master),
                    history: VecDeque::new(),
                },
            );
            self.order.lock().push(session_id.clone());
        }

        let mgr = self.clone();
        let sid = session_id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).to_string();
                        if let Some(sess) = mgr.sessions.lock().get_mut(&sid) {
                            sess.append_history(&buf[..n]);
                        }
                        let _ = app.emit(
                            "pty-output",
                            PtyOutputPayload {
                                session_id: sid.clone(),
                                data: chunk,
                            },
                        );
                    }
                    Err(_) => break,
                }
            }
            if let Some(sess) = mgr.sessions.lock().get_mut(&sid) {
                sess.alive = false;
            }
            let _ = app.emit("pty-exit", PtyExitPayload { session_id: sid });
            let _ = app.emit("pty-changed", ());
        });

        Ok(info)
    }

    pub fn write(&self, session_id: &str, data: &str) -> anyhow::Result<()> {
        let mut sessions = self.sessions.lock();
        if let Some(sess) = sessions.get_mut(session_id) {
            if let Some(ref mut w) = sess.writer {
                w.write_all(data.as_bytes())?;
                w.flush()?;
            }
        }
        Ok(())
    }

    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> anyhow::Result<()> {
        let sessions = self.sessions.lock();
        if let Some(sess) = sessions.get(session_id) {
            if let Some(ref m) = sess.master {
                m.resize(PtySize {
                    rows: rows.max(5),
                    cols: cols.max(20),
                    pixel_width: 0,
                    pixel_height: 0,
                })?;
            }
        }
        Ok(())
    }

    pub fn close(&self, session_id: &str) -> anyhow::Result<()> {
        self.sessions.lock().remove(session_id);
        self.order.lock().retain(|id| id != session_id);
        Ok(())
    }
}

pub type SharedPtyManager = Arc<PtyManager>;
