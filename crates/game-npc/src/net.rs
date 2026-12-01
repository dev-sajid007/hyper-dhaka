//! Walk graph runtime: adjacency and A* routing.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use game_protocol::{Poi, WalkEdge, WalkGraph, WalkKind};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum NetError {
    #[error("edge {0} refers to a missing node")]
    BadEdge(usize),
    #[error("place {0} refers to a missing node")]
    BadPoi(usize),
    #[error("node {0} is not finite")]
    BadNode(usize),
}

pub struct WalkNet {
    pub nodes: Vec<[f32; 2]>,
    pub edges: Vec<WalkEdge>,
    pub pois: Vec<Poi>,
    /// node → (neighbour, edge index)
    pub adj: Vec<Vec<(usize, usize)>>,
}

#[derive(Copy, Clone, PartialEq)]
struct Open {
    f: f32,
    node: usize,
}

impl Eq for Open {}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> Ordering {
        o.f.total_cmp(&self.f).then(o.node.cmp(&self.node))
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

pub fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl WalkNet {
    pub fn new(g: &WalkGraph) -> Result<Self, NetError> {
        let n = g.nodes.len();
        if let Some(i) = g.nodes.iter().position(|p| !(p[0].is_finite() && p[1].is_finite())) {
            return Err(NetError::BadNode(i));
        }
        let mut adj = vec![Vec::new(); n];
        for (i, e) in g.edges.iter().enumerate() {
            let (a, b) = (e.a as usize, e.b as usize);
            if a >= n || b >= n || a == b {
                return Err(NetError::BadEdge(i));
            }
            adj[a].push((b, i));
            adj[b].push((a, i));
        }
        if let Some(i) = g.pois.iter().position(|p| p.node as usize >= n) {
            return Err(NetError::BadPoi(i));
        }
        Ok(Self { nodes: g.nodes.clone(), edges: g.edges.clone(), pois: g.pois.clone(), adj })
    }

    /// Cost of walking an edge: length plus penalties steering people to
    /// sidewalks and proper crossings (jaywalkers mind informal ones less).
    pub fn cost(&self, edge: usize, jaywalker: bool) -> f32 {
        let e = &self.edges[edge];
        let len = dist(self.nodes[e.a as usize], self.nodes[e.b as usize]);
        match e.kind {
            WalkKind::Path => len,
            WalkKind::Shoulder => len * 1.15,
            WalkKind::Marked => len + 5.0,
            WalkKind::Signal => len + 10.0,
            WalkKind::Informal => len + if jaywalker { 3.0 } else { 60.0 },
        }
    }

    /// Node sequence from `from` to `to` (inclusive), or `None` if unreachable.
    pub fn route(&self, from: usize, to: usize, jaywalker: bool) -> Option<Vec<usize>> {
        if from == to {
            return Some(vec![from]);
        }
        let n = self.nodes.len();
        let mut g = vec![f32::INFINITY; n];
        let mut came: Vec<usize> = vec![usize::MAX; n];
        let mut open = BinaryHeap::new();
        g[from] = 0.0;
        open.push(Open { f: dist(self.nodes[from], self.nodes[to]), node: from });
        while let Some(Open { node, .. }) = open.pop() {
            if node == to {
                let mut path = vec![to];
                let mut c = to;
                while c != from {
                    c = came[c];
                    path.push(c);
                }
                path.reverse();
                return Some(path);
            }
            for &(next, edge) in &self.adj[node] {
                let ng = g[node] + self.cost(edge, jaywalker);
                if ng < g[next] {
                    g[next] = ng;
                    came[next] = node;
                    open.push(Open { f: ng + dist(self.nodes[next], self.nodes[to]), node: next });
                }
            }
        }
        None
    }

    /// The edge joining two adjacent nodes.
    pub fn edge_between(&self, a: usize, b: usize) -> Option<usize> {
        self.adj[a].iter().find(|(n, _)| *n == b).map(|(_, e)| *e)
    }
}
