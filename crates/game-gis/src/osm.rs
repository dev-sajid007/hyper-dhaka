//! Overpass JSON (`out body`) parsing into id-indexed nodes and ways.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

pub type Tags = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Element {
    Node {
        id: i64,
        lat: f64,
        lon: f64,
        #[serde(default)]
        tags: Tags,
    },
    Way {
        id: i64,
        #[serde(default)]
        nodes: Vec<i64>,
        #[serde(default)]
        tags: Tags,
    },
    Relation {
        #[allow(dead_code)]
        id: i64,
    },
}

#[derive(Deserialize)]
struct Osm3s {
    #[serde(default)]
    timestamp_osm_base: String,
}

#[derive(Deserialize)]
struct Raw {
    elements: Vec<Element>,
    osm3s: Option<Osm3s>,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub lat: f64,
    pub lon: f64,
    pub tags: Tags,
}

#[derive(Debug, Clone)]
pub struct Way {
    pub id: i64,
    pub nodes: Vec<i64>,
    pub tags: Tags,
}

impl Way {
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags.get(k).map(String::as_str)
    }

    pub fn is_closed(&self) -> bool {
        self.nodes.len() >= 4 && self.nodes.first() == self.nodes.last()
    }
}

#[derive(Debug, Clone)]
pub struct OsmData {
    pub nodes: HashMap<i64, Node>,
    /// Sorted by id for deterministic output.
    pub ways: Vec<Way>,
    pub timestamp: String,
    pub relations_skipped: usize,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid Overpass JSON: {0}")]
pub struct ParseError(#[from] serde_json::Error);

pub fn parse(bytes: &[u8]) -> Result<OsmData, ParseError> {
    let raw: Raw = serde_json::from_slice(bytes)?;
    let mut nodes = HashMap::new();
    let mut ways = Vec::new();
    let mut relations_skipped = 0;
    for e in raw.elements {
        match e {
            Element::Node { id, lat, lon, tags } => {
                nodes.insert(id, Node { lat, lon, tags });
            }
            Element::Way { id, nodes, tags } => ways.push(Way { id, nodes, tags }),
            Element::Relation { .. } => relations_skipped += 1,
        }
    }
    ways.sort_by_key(|w| w.id);
    Ok(OsmData {
        nodes,
        ways,
        timestamp: raw.osm3s.map(|o| o.timestamp_osm_base).unwrap_or_default(),
        relations_skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_overpass_elements() {
        let json = br#"{"osm3s":{"timestamp_osm_base":"2026-12-01T11:33:00Z"},"elements":[
            {"type":"node","id":1,"lat":23.8,"lon":90.3},
            {"type":"node","id":2,"lat":23.9,"lon":90.4,"tags":{"highway":"crossing"}},
            {"type":"way","id":10,"nodes":[1,2],"tags":{"highway":"primary"}},
            {"type":"way","id":5,"nodes":[2,1,2,1]},
            {"type":"relation","id":7,"members":[]}]}"#;
        let d = parse(json).unwrap();
        assert_eq!(d.nodes.len(), 2);
        assert_eq!(d.ways.iter().map(|w| w.id).collect::<Vec<_>>(), vec![5, 10]);
        assert_eq!(d.ways[1].tag("highway"), Some("primary"));
        assert!(!d.ways[1].is_closed());
        assert_eq!(d.timestamp, "2026-12-01T11:33:00Z");
        assert_eq!(d.relations_skipped, 1);
    }
}
