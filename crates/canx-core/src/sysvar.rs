use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio::sync::broadcast;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum SysVarValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
}

impl SysVarValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            SysVarValue::Int(v) => Some(*v as f64),
            SysVarValue::Float(v) => Some(*v),
            SysVarValue::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SysVarDef {
    /// Hierarchical name, e.g. "Vehicle::Ignition" or "Test::Fault::MuteBMS"
    pub name: String,
    pub value: SysVarValue,
    pub initial_value: SysVarValue,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SysVarChangedEvent {
    pub name: String,
    pub value: SysVarValue,
    pub timestamp_us: u64,
    pub source: String,
}

pub struct SysVarStore {
    vars: RwLock<BTreeMap<String, SysVarDef>>,
    tx: broadcast::Sender<SysVarChangedEvent>,
}

impl SysVarStore {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self {
            vars: RwLock::new(BTreeMap::new()),
            tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SysVarChangedEvent> {
        self.tx.subscribe()
    }

    pub fn define(&self, def: SysVarDef) {
        let mut map = self.vars.write();
        map.insert(def.name.clone(), def);
    }

    pub fn update_def(&self, old_name: &str, def: SysVarDef, timestamp_us: u64) {
        let mut map = self.vars.write();
        if old_name != def.name {
            map.remove(old_name);
        }
        let val = def.value.clone();
        let new_name = def.name.clone();
        map.insert(new_name.clone(), def);
        drop(map);
        let _ = self.tx.send(SysVarChangedEvent {
            name: new_name,
            value: val,
            timestamp_us,
            source: "ui_edit".to_string(),
        });
    }

    pub fn remove(&self, name: &str) -> bool {
        self.vars.write().remove(name).is_some()
    }

    pub fn list(&self) -> Vec<SysVarDef> {
        self.vars.read().values().cloned().collect()
    }

    pub fn get(&self, name: &str) -> Option<SysVarValue> {
        self.vars.read().get(name).map(|d| d.value.clone())
    }

    pub fn set(
        &self,
        name: &str,
        value: SysVarValue,
        timestamp_us: u64,
        source: impl Into<String>,
    ) -> Option<SysVarChangedEvent> {
        let mut map = self.vars.write();
        let entry = map.get_mut(name)?;
        if entry.value == value {
            return None;
        }
        entry.value = value.clone();
        let ev = SysVarChangedEvent {
            name: name.to_string(),
            value,
            timestamp_us,
            source: source.into(),
        };
        let _ = self.tx.send(ev.clone());
        Some(ev)
    }

    pub fn reset_all(&self) {
        let mut map = self.vars.write();
        for def in map.values_mut() {
            def.value = def.initial_value.clone();
        }
    }

    pub fn load_defs(&self, defs: Vec<SysVarDef>) {
        let mut map = self.vars.write();
        map.clear();
        for d in defs {
            map.insert(d.name.clone(), d);
        }
    }
}

impl Default for SysVarStore {
    fn default() -> Self {
        Self::new()
    }
}
