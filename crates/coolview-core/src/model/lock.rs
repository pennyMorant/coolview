use serde::{Deserialize, Serialize};

use super::ProcessIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SocketProtocol {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSocketEntry {
    pub protocol: SocketProtocol,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub state: String,
    pub pid: Option<u32>,
    pub process_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileLockMatch {
    pub id: ProcessIdentity,
    pub process_name: String,
    pub fd_or_map: String,
    pub matched_path: String,
    pub lock_mode: String,
}
