//! History shares immutable wire buffers with the live document. Keeping
//! decoded trees only near the cursor bounds the extra cost of large arrays.
use super::{Document, Layer, Source};
use anyhow::{Result, ensure};
use std::sync::Arc;

pub struct Checkpoint {
    source: Arc<Source>,
    layers: Vec<SavedLayer>,
    edit_bytes: usize,
}

enum SavedLayer {
    Decoded(Layer),
    Encoded(&'static str, Arc<Vec<u8>>),
}

impl Document {
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            source: self.source.clone(),
            layers: self
                .layers
                .iter()
                .cloned()
                .map(SavedLayer::Decoded)
                .collect(),
            edit_bytes: self.edit_bytes(),
        }
    }

    /// Restore only into the same open document. Do not change its world,
    /// coordinates, original records or any live layer on failure.
    pub fn restore(&mut self, checkpoint: &Checkpoint) -> Result<()> {
        ensure!(
            Arc::ptr_eq(&self.source, &checkpoint.source),
            "unrelated tag history"
        );
        let mut layers = Vec::with_capacity(checkpoint.layers.len());
        for saved in &checkpoint.layers {
            layers.push(match saved {
                SavedLayer::Decoded(layer) => layer.clone(),
                SavedLayer::Encoded(name, bytes) => {
                    if let Some(layer) = self
                        .layers
                        .iter()
                        .find(|l| l.name == *name && Arc::ptr_eq(&l.bytes, bytes))
                    {
                        layer.clone()
                    } else {
                        Layer {
                            name,
                            bytes: bytes.clone(),
                            value: Arc::new(crate::nbt_wire::editable(bytes)?),
                            rebuild_error: None,
                        }
                    }
                }
            });
        }
        self.layers = layers;
        Ok(())
    }
}

impl Checkpoint {
    pub fn edit_bytes(&self) -> usize {
        self.edit_bytes
    }

    /// Skip small layers and keep the exact view the compatibility reader
    /// produced for records with ambiguous fields.
    pub fn compact(&mut self) {
        for saved in &mut self.layers {
            if let SavedLayer::Decoded(layer) = saved
                && layer.bytes.len() >= 64 * 1024
                && layer.rebuild_error.is_none()
            {
                *saved = SavedLayer::Encoded(layer.name, layer.bytes.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{selection::Region, tags::history_bytes};
    use fastnbt::{ByteArray, Value};

    fn fixture() -> Result<Document> {
        let mut layers = vec![];
        for name in ["region", "poi"] {
            let value = Value::Compound(std::collections::HashMap::from([(
                "a".into(),
                Value::ByteArray(ByteArray::new(vec![37; 1 << 16])),
            )]));
            layers.push(Layer {
                name,
                bytes: history_bytes(fastnbt::to_bytes(&value)?),
                value: Arc::new(value),
                rebuild_error: None,
            });
        }
        Ok(Document {
            x: 0,
            z: 0,
            paths: Default::default(),
            source: Arc::new(Source {
                position: (Region(0, 0), 0),
                records: layers.iter().map(|l| (l.name, l.bytes.clone())).collect(),
            }),
            layers,
        })
    }

    #[test]
    fn compact_history_drops_old_trees_and_reuses_unchanged_layers() -> Result<()> {
        let mut doc = fixture()?;
        let old = Arc::downgrade(&doc.layers[0].value);
        let poi = doc.layers[1].value.clone();
        let mut saved = doc.checkpoint();
        doc.remove_root("region")?;
        assert!(old.upgrade().is_some());
        saved.compact();
        assert!(old.upgrade().is_none());
        doc.restore(&saved)?;
        assert!(!doc.dirty());
        assert!(Arc::ptr_eq(&poi, &doc.layers[1].value));
        assert_eq!(
            doc.get("region", &["a".into(), "0".into()])?.as_ref(),
            &Value::Byte(37)
        );
        Ok(())
    }

    #[test]
    fn restore_rejects_another_document_or_bad_data_atomically() -> Result<()> {
        let mut doc = fixture()?;
        let mut saved = doc.checkpoint();
        doc.remove_root("region")?;
        assert!(doc.restore(&fixture()?.checkpoint()).is_err());
        assert!(!doc.has_root("region"));
        saved.compact();
        saved.layers[1] = SavedLayer::Encoded("poi", Arc::new(vec![]));
        assert!(doc.restore(&saved).is_err());
        assert!(!doc.has_root("region"));
        assert!(doc.has_root("poi"));
        Ok(())
    }
}
