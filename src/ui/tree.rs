//! Builds the collapsible topic tree from the store.

use riont_store::store::Store;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone)]
pub struct TreeRow {
    pub depth: usize,
    /// Directory name or topic leaf name.
    pub label: String,
    /// Full path (directory prefix or topic name).
    pub path: String,
    pub is_topic: bool,
    /// Visible descendant topic count (`0` for topics).
    pub child_count: usize,
}

struct Node<'a> {
    dirs: BTreeMap<&'a str, Node<'a>>,
    topics: Vec<&'a str>,
    topic_count: usize,
}

impl<'a> Node<'a> {
    fn new() -> Self {
        Node {
            dirs: BTreeMap::new(),
            topics: Vec::new(),
            topic_count: 0,
        }
    }
}

fn insert_topic<'a>(root: &mut Node<'a>, topic: &'a str) {
    // NT4 topic names are absolute ("/a/b/c"); strip the leading slash.
    let topic = topic.strip_prefix('/').unwrap_or(topic);
    let mut node = root;
    node.topic_count += 1;
    let mut rest = topic;
    while let Some((dir, tail)) = rest.split_once('/') {
        node = node.dirs.entry(dir).or_insert_with(Node::new);
        node.topic_count += 1;
        rest = tail;
    }
    node.topics.push(rest);
}

fn walk<'a>(
    node: &Node<'a>,
    prefix: &str,
    depth: usize,
    expanded: &HashSet<String>,
    out: &mut Vec<TreeRow>,
) {
    for (&name, child) in &node.dirs {
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            let mut p = String::with_capacity(prefix.len() + 1 + name.len());
            p.push_str(prefix);
            p.push('/');
            p.push_str(name);
            p
        };
        let is_open = expanded.contains(&path);
        let mut label = String::with_capacity(4 + name.len());
        label.push_str(if is_open { "[-] " } else { "[+] " });
        label.push_str(name);
        out.push(TreeRow {
            depth,
            label,
            path: path.clone(),
            is_topic: false,
            child_count: child.topic_count,
        });
        if is_open {
            walk(child, &path, depth + 1, expanded, out);
        }
    }
    for &topic in &node.topics {
        let path = if prefix.is_empty() {
            topic.to_string()
        } else {
            let mut p = String::with_capacity(prefix.len() + 1 + topic.len());
            p.push_str(prefix);
            p.push('/');
            p.push_str(topic);
            p
        };
        out.push(TreeRow {
            depth,
            label: topic.to_string(),
            path,
            is_topic: true,
            child_count: 0,
        });
    }
}

/// Flat row list for rendering. Borrows topic segments from `Store` while
/// building the temporary trie (zero `Vec<&str>` or existing-dir allocations).
pub fn build_tree(store: &Store, expanded: &HashSet<String>, hide_internal: bool) -> Vec<TreeRow> {
    let mut root = Node::new();
    for name in store.topics.keys() {
        if hide_internal && crate::app::is_internal_topic(name) {
            continue;
        }
        insert_topic(&mut root, name.as_str());
    }
    let mut rows = Vec::new();
    walk(&root, "", 0, expanded, &mut rows);
    rows
}
