//! Numbers for the nodes of [`crate::Tree`], as file systems of Unix name
//! their files.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use apeiron::{Kind, Time};

use crate::tree::{Child, Node};

struct Table {
    /// By inode number - 1; the first is the root.
    nodes: Vec<Child>,
    numbers: HashMap<Node, u64>,
}

pub(crate) struct Inodes(Mutex<Table>);

impl Inodes {
    /// Only the root, whose number is 1.
    pub(crate) fn new() -> Self {
        let root = Child {
            name: Vec::new(),
            node: Node::Folder(String::new()),
            kind: Kind::Dir,
            size: 0,
            mode: 0o555,
            mtime: Time {
                seconds: 0,
                nanos: 0,
            },
            target: None,
        };
        Inodes(Mutex::new(Table {
            numbers: HashMap::from([(root.node.clone(), 1)]),
            nodes: vec![root],
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of `child`, given the first time it is seen.
    pub(crate) fn number(&self, child: &Child) -> u64 {
        let mut table = self.lock();
        if let Some(&n) = table.numbers.get(&child.node) {
            return n;
        }
        table.nodes.push(child.clone());
        let n = table.nodes.len() as u64;
        table.numbers.insert(child.node.clone(), n);
        n
    }

    pub(crate) fn get(&self, number: u64) -> Option<Child> {
        let index = usize::try_from(number).ok()?.checked_sub(1)?;
        self.lock().nodes.get(index).cloned()
    }
}
