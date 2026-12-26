//! Explicit bookmark editing only; the reader and renderer remain PDFium.
use super::{BookmarkEdit, OutlineItem};
use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};
use std::collections::HashSet;

pub(super) fn error() -> String {
    crate::i18n::pick("书签结构无法安全对应，未保存。请先保存页面编辑并重新打开 PDF 后再试。", "The bookmark structure could not be matched safely. Nothing was saved; save page edits and reopen before retrying.").into()
}

#[derive(Clone)]
struct Node {
    id: u64,
    object: ObjectId,
    title: String,
    open: bool,
    children: Vec<Node>,
}

fn reference(dict: &Dictionary, key: &[u8]) -> Result<Option<ObjectId>, String> {
    match dict.get(key) {
        Err(_) => Ok(None),
        Ok(Object::Reference(id)) => Ok(Some(*id)),
        _ => Err(error()),
    }
}

fn collect(
    doc: &Document,
    parent: ObjectId,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
    next_id: &mut u64,
) -> Result<Vec<Node>, String> {
    if depth > 32 {
        return Err(error());
    }
    let parent_dict = doc.get_dictionary(parent).map_err(|_| error())?;
    let mut next = reference(parent_dict, b"First")?;
    let last = reference(parent_dict, b"Last")?;
    let mut prev = None;
    let mut result = Vec::new();
    while let Some(object) = next {
        if !seen.insert(object) || seen.len() > 20_000 {
            return Err(error());
        }
        let dict = doc.get_dictionary(object).map_err(|_| error())?;
        if reference(dict, b"Parent")? != Some(parent) || reference(dict, b"Prev")? != prev {
            return Err(error());
        }
        let title = dict
            .get(b"Title")
            .ok()
            .and_then(|obj| doc.dereference(obj).ok())
            .and_then(|(_, obj)| lopdf::decode_text_string(obj).ok())
            .ok_or_else(error)?;
        let id = *next_id;
        *next_id += 1;
        let children =
            if reference(dict, b"First")?.is_some() || reference(dict, b"Last")?.is_some() {
                collect(doc, object, depth + 1, seen, next_id)?
            } else {
                Vec::new()
            };
        let open = dict.get(b"Count").and_then(Object::as_i64).unwrap_or(0) >= 0;
        result.push(Node {
            id,
            object,
            title,
            open,
            children,
        });
        prev = Some(object);
        next = reference(dict, b"Next")?;
    }
    if prev != last {
        return Err(error());
    }
    Ok(result)
}

fn find(nodes: &[Node], id: u64) -> Option<(&Node, u16)> {
    fn walk(nodes: &[Node], id: u64, depth: u16) -> Option<(&Node, u16)> {
        for n in nodes {
            if n.id == id {
                return Some((n, depth));
            }
            if let Some(found) = walk(&n.children, id, depth + 1) {
                return Some(found);
            }
        }
        None
    }
    walk(nodes, id, 0)
}

fn find_mut(nodes: &mut [Node], id: u64) -> Option<&mut Node> {
    for node in nodes {
        if node.id == id {
            return Some(node);
        }
        if let Some(found) = find_mut(&mut node.children, id) {
            return Some(found);
        }
    }
    None
}

fn remove(nodes: &mut Vec<Node>, id: u64) -> bool {
    if let Some(i) = nodes.iter().position(|n| n.id == id) {
        let node = nodes.remove(i);
        // Delete the selected entry only, not the rest of the chapter.
        nodes.splice(i..i, node.children);
        return true;
    }
    nodes.iter_mut().any(|n| remove(&mut n.children, id))
}

fn visible(nodes: &[Node]) -> i64 {
    nodes
        .iter()
        .map(|n| 1 + if n.open { visible(&n.children) } else { 0 })
        .sum()
}

fn link(dict: &mut Dictionary, key: &'static str, id: Option<ObjectId>) {
    if let Some(id) = id {
        dict.set(key, id);
    } else {
        dict.remove(key.as_bytes());
    }
}

fn write_links(
    doc: &mut Document,
    parent: ObjectId,
    nodes: &[Node],
    root: bool,
) -> Result<(), String> {
    {
        let dict = doc.get_dictionary_mut(parent).map_err(|_| error())?;
        link(dict, "First", nodes.first().map(|n| n.object));
        link(dict, "Last", nodes.last().map(|n| n.object));
        let count = visible(nodes);
        let open = root || dict.get(b"Count").and_then(Object::as_i64).unwrap_or(0) >= 0;
        if root || !nodes.is_empty() {
            dict.set("Count", if open { count } else { -count });
        } else {
            dict.remove(b"Count");
        }
    }
    for (i, node) in nodes.iter().enumerate() {
        let dict = doc.get_dictionary_mut(node.object).map_err(|_| error())?;
        dict.set("Parent", parent);
        link(dict, "Prev", i.checked_sub(1).map(|j| nodes[j].object));
        link(dict, "Next", nodes.get(i + 1).map(|n| n.object));
        write_links(doc, node.object, &node.children, false)?;
    }
    Ok(())
}

type OutlineFingerprint = Vec<(u16, String, Option<Vec<u8>>)>;

pub(super) fn fingerprint(bytes: &[u8]) -> Result<OutlineFingerprint, String> {
    let doc = super::smart_compression::load(bytes).map_err(|_| error())?;
    let cat = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| error())?;
    let cat = doc.get_dictionary(cat).map_err(|_| error())?;
    let Some(root) = reference(cat, b"Outlines")? else {
        return Ok(Vec::new());
    };
    let nodes = collect(&doc, root, 0, &mut HashSet::new(), &mut 0)?;
    fn walk(
        doc: &Document,
        nodes: &[Node],
        depth: u16,
        out: &mut OutlineFingerprint,
    ) -> Result<(), String> {
        for n in nodes {
            let dict = doc.get_dictionary(n.object).map_err(|_| error())?;
            let action = dict
                .get(b"A")
                .ok()
                .and_then(|o| doc.dereference(o).ok())
                .and_then(|(_, o)| o.as_dict().ok());
            let kind = action
                .and_then(|a| a.get(b"S").ok())
                .and_then(|v| v.as_name().ok())
                .map(|v| v.to_vec());
            out.push((depth, n.title.clone(), kind));
            walk(doc, &n.children, depth + 1, out)?;
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&doc, &nodes, 0, &mut out)?;
    Ok(out)
}

pub(super) fn apply(
    bytes: &[u8],
    source_outline: &[OutlineItem],
    current_outline: &[OutlineItem],
    sources: &[u32],
    edits: &[BookmarkEdit],
) -> Result<Vec<u8>, String> {
    let mut doc = super::smart_compression::load(bytes).map_err(|_| error())?;
    let catalog = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| error())?;
    let catalog_dict = doc.get_dictionary(catalog).map_err(|_| error())?;
    let original_root = reference(catalog_dict, b"Outlines")?;
    let mut nodes = if let Some(root) = original_root {
        collect(&doc, root, 0, &mut HashSet::new(), &mut 0)?
    } else {
        Vec::new()
    };
    // Match every displayed source entry against the untouched raw preorder.
    // Unsupported hidden actions remain in the tree, not rebuilt from UI rows.
    for item in source_outline {
        let (node, depth) = find(&nodes, item.id).ok_or_else(error)?;
        let title = node.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title != item.title || depth != item.depth {
            return Err(error());
        }
    }
    // For directly specified destinations, ensure the staged page tree agrees
    // with the remapped active source page, never a former visual index.
    let pages = doc.get_pages().into_values().collect::<Vec<_>>();
    if pages.len() != sources.len() {
        return Err(error());
    }
    for item in current_outline {
        let (node, depth) = find(&nodes, item.id).ok_or_else(error)?;
        if depth != item.depth {
            return Err(error());
        }
        if let Some(page) = item.page {
            let d = doc.get_dictionary(node.object).map_err(|_| error())?;
            let dest = d.get(b"Dest").ok().or_else(|| {
                let (_, a) = doc.dereference(d.get(b"A").ok()?).ok()?;
                let a = a.as_dict().ok()?;
                if a.get(b"S").and_then(Object::as_name).ok() != Some(b"GoTo") {
                    return None;
                }
                a.get(b"D").ok()
            });
            if let Some(Object::Array(v)) =
                dest.and_then(|d| doc.dereference(d).ok().map(|(_, o)| o))
                && let Some(Object::Reference(page_id)) = v.first()
                && pages.get(page as usize) != Some(page_id)
            {
                return Err(error());
            }
        }
    }
    let mut page_map: std::collections::HashMap<u64, u32> = current_outline
        .iter()
        .filter_map(|n| Some((n.id, n.page?)))
        .collect();
    let mut structural = false;
    for edit in edits {
        match edit {
            BookmarkEdit::Rename { id, title } => {
                if title.trim().is_empty() || title.len() > 16_384 {
                    return Err(error());
                }
                let node = find_mut(&mut nodes, *id).ok_or_else(error)?;
                doc.get_dictionary_mut(node.object)
                    .map_err(|_| error())?
                    .set("Title", lopdf::text_string(title));
                node.title = title.clone();
            }
            BookmarkEdit::Delete { id } => {
                if !remove(&mut nodes, *id) {
                    return Err(error());
                }
                structural = true;
            }
            BookmarkEdit::Add {
                id,
                title,
                source_page,
            } => {
                if *id < 1 << 63
                    || find(&nodes, *id).is_some()
                    || title.trim().is_empty()
                    || title.len() > 16_384
                {
                    return Err(error());
                }
                let slot = sources
                    .iter()
                    .position(|p| p == source_page)
                    .ok_or_else(error)?;
                let page = pages[slot];
                page_map.insert(*id, slot as u32);
                let object = doc.add_object(dictionary! {
                    "Title"=>lopdf::text_string(title),
                    "Dest"=>vec![Object::Reference(page),Object::Name(b"Fit".to_vec())],
                });
                nodes.push(Node {
                    id: *id,
                    object,
                    title: title.clone(),
                    open: true,
                    children: Vec::new(),
                });
                structural = true;
            }
        }
    }
    if sources.windows(2).any(|p| p[0] > p[1]) {
        fn sort(nodes: &mut [Node], pages: &std::collections::HashMap<u64, u32>) {
            for n in nodes.iter_mut() {
                sort(&mut n.children, pages)
            }
            let mut vals: Vec<_> = nodes
                .iter()
                .filter(|n| pages.contains_key(&n.id))
                .cloned()
                .collect();
            vals.sort_by_key(|n| pages[&n.id]);
            let mut vals = vals.into_iter();
            for n in nodes {
                if pages.contains_key(&n.id) {
                    *n = vals.next().unwrap()
                }
            }
        }
        sort(&mut nodes, &page_map);
        structural = true;
    }
    if structural {
        let root = if let Some(root) = original_root {
            root
        } else {
            let root = doc.add_object(dictionary! {"Type"=>"Outlines"});
            doc.get_dictionary_mut(catalog)
                .map_err(|_| error())?
                .set("Outlines", root);
            root
        };
        write_links(&mut doc, root, &nodes, true)?;
    }
    let mut output = Vec::new();
    doc.save_to(&mut output).map_err(|_| error())?;
    let verified = super::smart_compression::load(&output).map_err(|_| error())?;
    if verified.get_pages() != doc.get_pages()
        || !super::smart_compression::same_graph(&doc, &verified)
    {
        return Err(error());
    }
    Ok(output)
}
