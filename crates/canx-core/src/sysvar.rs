use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::broadcast;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum SysVarValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
    Struct(BTreeMap<String, SysVarValue>),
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

    /// Recursively flatten all numeric/boolean values (including struct fields) into `(path, f64)` pairs
    /// for Oscilloscope recording and signal pickers.
    pub fn flatten_numeric(&self, prefix: &str) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        match self {
            SysVarValue::Struct(fields) => {
                for (k, v) in fields {
                    let next = format!("{}.{}", prefix, k);
                    out.extend(v.flatten_numeric(&next));
                }
            }
            other => {
                if let Some(n) = other.as_f64() {
                    out.push((prefix.to_string(), n));
                }
            }
        }
        out
    }

    /// Recursively list all leaf dot-paths (e.g., `"Vehicle::Motor.rpm"`).
    pub fn leaf_paths(&self, prefix: &str) -> Vec<String> {
        match self {
            SysVarValue::Struct(fields) => {
                let mut out = Vec::new();
                for (k, v) in fields {
                    let next = format!("{}.{}", prefix, k);
                    out.extend(v.leaf_paths(&next));
                }
                out
            }
            _ => vec![prefix.to_string()],
        }
    }

    pub fn get_field_path(&self, path: &[&str]) -> Option<SysVarValue> {
        if path.is_empty() {
            return Some(self.clone());
        }
        match self {
            SysVarValue::Struct(fields) => fields.get(path[0])?.get_field_path(&path[1..]),
            _ => None,
        }
    }

    pub fn set_field_path(&mut self, path: &[&str], value: SysVarValue) -> bool {
        if path.is_empty() {
            if *self == value {
                return false;
            }
            *self = value;
            return true;
        }
        if let SysVarValue::Struct(fields) = self {
            if path.len() == 1 {
                let changed = fields.get(path[0]) != Some(&value);
                fields.insert(path[0].to_string(), value);
                return changed;
            }
            if let Some(child) = fields.get_mut(path[0]) {
                return child.set_field_path(&path[1..], value);
            }
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SysVarFieldDef {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

/// Derive a default group name from a hierarchical SysVar name if `group` is empty.
pub fn infer_sysvar_group(name: &str, explicit_group: &str) -> String {
    let trimmed = explicit_group.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Some((prefix, _)) = name.split_once("::") {
        let p = prefix.trim();
        if !p.is_empty() {
            return p.to_string();
        }
    }
    "General".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SysVarDef {
    /// Hierarchical name, e.g. "Vehicle::Ignition" or "Powertrain::MotorState"
    pub name: String,
    /// Logical group/folder name, e.g. "Vehicle", "Powertrain/BMS", "FaultInjection"
    #[serde(default)]
    pub group: String,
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
    /// Optional field metadata when `value` is `SysVarValue::Struct`
    #[serde(default)]
    pub fields: Vec<SysVarFieldDef>,
}

impl SysVarDef {
    pub fn effective_group(&self) -> String {
        infer_sysvar_group(&self.name, &self.group)
    }

    pub fn normalize(mut self) -> Self {
        self.group = infer_sysvar_group(&self.name, &self.group);
        self
    }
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
        let def = def.normalize();
        let mut map = self.vars.write();
        map.insert(def.name.clone(), def);
    }

    pub fn update_def(&self, old_name: &str, def: SysVarDef, timestamp_us: u64) {
        let def = def.normalize();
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

    pub fn list_groups(&self) -> Vec<String> {
        let map = self.vars.read();
        let set: BTreeSet<String> = map.values().map(|d| d.effective_group()).collect();
        set.into_iter().collect()
    }

    pub fn list_by_group(&self, group: &str) -> Vec<SysVarDef> {
        self.vars
            .read()
            .values()
            .filter(|d| d.effective_group() == group)
            .cloned()
            .collect()
    }

    /// Get a SysVar value by exact name OR dot-path into a Struct (e.g. `"Vehicle::Motor.rpm"`).
    pub fn get(&self, name: &str) -> Option<SysVarValue> {
        let map = self.vars.read();
        if let Some(d) = map.get(name) {
            return Some(d.value.clone());
        }
        if let Some((root, rest)) = name.split_once('.') {
            if let Some(d) = map.get(root) {
                let parts: Vec<&str> = rest.split('.').collect();
                return d.value.get_field_path(&parts);
            }
        }
        None
    }

    /// Set a SysVar value by exact name OR dot-path into a Struct (e.g. `"Vehicle::Motor.rpm"`).
    pub fn set(
        &self,
        name: &str,
        value: SysVarValue,
        timestamp_us: u64,
        source: impl Into<String>,
    ) -> Option<SysVarChangedEvent> {
        let src = source.into();
        let mut map = self.vars.write();

        // Direct top-level match
        if let Some(entry) = map.get_mut(name) {
            if entry.value == value {
                return None;
            }
            entry.value = value.clone();
            let ev = SysVarChangedEvent {
                name: name.to_string(),
                value,
                timestamp_us,
                source: src,
            };
            let _ = self.tx.send(ev.clone());
            return Some(ev);
        }

        // Dot-path into a Struct SysVar, e.g. "Vehicle::MotorState.rpm"
        if let Some((root, rest)) = name.split_once('.') {
            if let Some(entry) = map.get_mut(root) {
                let parts: Vec<&str> = rest.split('.').collect();
                if entry.value.set_field_path(&parts, value.clone()) {
                    let full_struct = entry.value.clone();
                    // Notify listeners of the parent struct update
                    let ev_root = SysVarChangedEvent {
                        name: root.to_string(),
                        value: full_struct,
                        timestamp_us,
                        source: src.clone(),
                    };
                    let _ = self.tx.send(ev_root);
                    // Also notify listeners subscribed specifically to the dot-path field
                    let ev_field = SysVarChangedEvent {
                        name: name.to_string(),
                        value,
                        timestamp_us,
                        source: src,
                    };
                    let _ = self.tx.send(ev_field.clone());
                    return Some(ev_field);
                }
            }
        }

        None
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
            let norm = d.normalize();
            map.insert(norm.name.clone(), norm);
        }
    }
}

impl Default for SysVarStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sysvar_groups_and_struct_dot_paths() {
        let store = SysVarStore::new();
        let mut fields = BTreeMap::new();
        fields.insert("rpm".to_string(), SysVarValue::Int(1200));
        fields.insert("temp_c".to_string(), SysVarValue::Float(42.5));
        fields.insert("active".to_string(), SysVarValue::Bool(true));

        store.define(SysVarDef {
            name: "Powertrain::MotorState".to_string(),
            group: "Powertrain".to_string(),
            value: SysVarValue::Struct(fields.clone()),
            initial_value: SysVarValue::Struct(fields),
            unit: String::new(),
            description: "Motor live state struct".to_string(),
            min: None,
            max: None,
            fields: vec![
                SysVarFieldDef {
                    name: "rpm".into(),
                    unit: "rpm".into(),
                    description: "Speed".into(),
                    min: Some(0.0),
                    max: Some(12000.0),
                },
                SysVarFieldDef {
                    name: "temp_c".into(),
                    unit: "°C".into(),
                    description: "Temperature".into(),
                    min: Some(-40.0),
                    max: Some(150.0),
                },
            ],
        });

        assert_eq!(store.list_groups(), vec!["Powertrain".to_string()]);
        assert_eq!(
            store.get("Powertrain::MotorState.rpm"),
            Some(SysVarValue::Int(1200))
        );

        // Update single struct field via dot-path
        let ev = store
            .set(
                "Powertrain::MotorState.rpm",
                SysVarValue::Int(3600),
                1000,
                "test",
            )
            .expect("field update event");
        assert_eq!(ev.name, "Powertrain::MotorState.rpm");
        assert_eq!(
            store.get("Powertrain::MotorState.rpm"),
            Some(SysVarValue::Int(3600))
        );

        // Flatten numeric fields for Oscilloscope
        let flat = store
            .get("Powertrain::MotorState")
            .unwrap()
            .flatten_numeric("Powertrain::MotorState");
        assert!(flat.contains(&("Powertrain::MotorState.rpm".to_string(), 3600.0)));
        assert!(flat.contains(&("Powertrain::MotorState.temp_c".to_string(), 42.5)));
        assert!(flat.contains(&("Powertrain::MotorState.active".to_string(), 1.0)));
    }
}
