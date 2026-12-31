//! The working session: the layers an agent has opened or produced, by id.

use crate::{Error, Layer, Result};
use std::collections::BTreeMap;

/// Layers by id. Ids are short, lowercase and unique within the session.
#[derive(Debug, Default, Clone)]
pub struct Session {
    layers: BTreeMap<String, Layer>,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a layer and returns its id. The id is the layer's own id made safe
    /// (`[a-z0-9_]`), with `_2`, `_3`, … appended when it is taken.
    /// Coordinates of `-0.0` become `0.0`.
    pub fn insert(&mut self, mut layer: Layer) -> String {
        let base = sanitize_id(&layer.id);
        let mut id = base.clone();
        let mut n = 2;
        while self.layers.contains_key(&id) {
            id = format!("{base}_{n}");
            n += 1;
        }
        layer.id = id.clone();
        layer.drop_negative_zeros();
        self.layers.insert(id.clone(), layer);
        id
    }

    pub fn get(&self, id: &str) -> Result<&Layer> {
        self.layers.get(id).ok_or_else(|| self.unknown(id))
    }

    pub fn get_mut(&mut self, id: &str) -> Result<&mut Layer> {
        if !self.layers.contains_key(id) {
            return Err(self.unknown(id));
        }
        Ok(self.layers.get_mut(id).expect("checked above"))
    }

    pub fn remove(&mut self, id: &str) -> Result<Layer> {
        self.layers.remove(id).ok_or_else(|| self.unknown(id))
    }

    /// Layer ids in order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.layers.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    fn unknown(&self, id: &str) -> Error {
        let available = if self.layers.is_empty() {
            "(the session is empty)".to_string()
        } else {
            self.ids().collect::<Vec<_>>().join(", ")
        };
        Error::UnknownLayer {
            id: id.to_string(),
            available,
        }
    }
}

/// `"Rīgas apkaimes (2015)"` → `"r_gas_apkaimes_2015"`. Empty input gives `"layer"`.
pub fn sanitize_id(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_');
    if out.is_empty() {
        "layer".into()
    } else {
        out.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(id: &str) -> Layer {
        Layer {
            id: id.into(),
            crs: None,
            features: vec![],
        }
    }

    #[test]
    fn ids_are_unique_and_safe() {
        let mut s = Session::new();
        assert_eq!(s.insert(layer("Apkaimes LKS-92")), "apkaimes_lks_92");
        assert_eq!(s.insert(layer("apkaimes_lks_92")), "apkaimes_lks_92_2");
        assert_eq!(s.insert(layer("")), "layer");
        assert_eq!(s.len(), 3);
        assert_eq!(s.get("layer").unwrap().id, "layer");
    }

    #[test]
    fn unknown_layer_lists_the_available_ones() {
        let mut s = Session::new();
        let err = s.get("x").unwrap_err().to_string();
        assert!(err.contains("session is empty"), "{err}");
        s.insert(layer("roads"));
        let err = s.get("x").unwrap_err().to_string();
        assert!(err.contains("roads"), "{err}");
    }

    #[test]
    fn negative_zeros_do_not_enter() {
        let mut s = Session::new();
        let mut l = layer("p");
        l.features.push(crate::Feature {
            geometry: Some(geo_types::Point::new(-0., -0.).into()),
            properties: Default::default(),
        });
        let id = s.insert(l);
        let Some(geo_types::Geometry::Point(p)) = s.get(&id).unwrap().features[0].geometry else {
            panic!("not a point");
        };
        assert!(p.x().is_sign_positive() && p.y().is_sign_positive());
    }
}
