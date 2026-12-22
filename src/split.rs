//! Odra 3 split builds (odradev/odra#953): the wasm of every contract is cut out of one build of
//! the whole crate, and the contract's schema is written into it afterwards.
//!
//! Built with `ODRA_BUILD_PROTOCOL=3`, a crate compiles every contract `Odra.toml` lists into one
//! wasm, and exports each contract's functions as `__odra__<crate>::<Struct>__<fn>`. [split] keeps
//! the exports of one contract under their plain names and drops the other contracts' ones;
//! wasm-opt then removes what nothing exported reaches. The contract schema cannot be compiled in
//! (every contract's would land in every wasm), so the build reserves a buffer described by a slot
//! in the data section, and [inject_schema] writes the schema there.
//!
//! Only the export section, and for the schema the data section, are rewritten; every other
//! section is copied byte for byte.

use std::collections::BTreeSet;

/// The prefix of a function a split build exports for a contract.
pub const EXPORT_PREFIX: &str = "__odra__";

/// The bytes the schema slot starts with (`odra_casper_wasm_env::schema_slot`).
const SLOT_MAGIC: &[u8; 16] = b"ODRA_SCHEMA_SLOT";
/// The slot layout this version writes: magic, version, buffer address, capacity, length.
const SLOT_VERSION: u32 = 1;
/// The size of the slot in bytes.
const SLOT_SIZE: usize = 32;
/// Where in the slot the schema length is.
const SLOT_LEN_OFFSET: usize = 28;

/// The schema buffer is sized to the largest schema rounded up to this, so a small change of a
/// schema changes neither the build nor its cache.
pub const SCHEMA_CAPACITY_STEP: usize = 4096;

const EXPORT_SECTION: u8 = 7;
const DATA_SECTION: u8 = 11;
const DATA_COUNT_SECTION: u8 = 12;

/// The capacity of the schema buffer for schemas of at most `largest` bytes: `largest` rounded up
/// to [SCHEMA_CAPACITY_STEP], 0 when there is no schema.
pub fn schema_capacity(largest: usize) -> usize {
    largest.div_ceil(SCHEMA_CAPACITY_STEP) * SCHEMA_CAPACITY_STEP
}

/// The contracts (`<crate>::<Struct>`) a combined wasm exports functions of.
pub fn exported_contracts(wasm: &[u8]) -> Result<BTreeSet<String>, String> {
    let module = Module::parse(wasm)?;
    Ok(module
        .exports()?
        .into_iter()
        .filter_map(|export| {
            let rest = export.name.strip_prefix(EXPORT_PREFIX)?;
            // `<crate>::<Struct>__<fn>`: the struct ends at the first `__` after the `::`.
            let (krate, tail) = rest.split_once("::")?;
            let (name, _) = tail.split_once("__")?;
            Some(format!("{krate}::{name}"))
        })
        .collect())
}

/// Why a contract could not be cut out of a combined wasm.
#[derive(Debug, PartialEq, Eq)]
pub enum SplitError {
    /// The wasm could not be read.
    Unreadable(String),
    /// The wasm exports no function of the contract.
    NoExports,
    /// The contract and its child both export a function of this name.
    ChildExportClash(String),
}

/// The wasm of `contract` (`<crate>::<Struct>`) cut out of the combined wasm `wasm`.
///
/// The export section keeps the exports without the [EXPORT_PREFIX] (the memory, `__heap_base`,
/// ...), and the contract's own exports renamed to the function name. With a `child`
/// (`<crate>::<Child>`, the contract a factory installs from its own code), the child's exports
/// are kept too, renamed, except its `call`. Every other contract's exports are dropped.
pub fn split(wasm: &[u8], contract: &str, child: Option<&str>) -> Result<Vec<u8>, SplitError> {
    let module = Module::parse(wasm).map_err(SplitError::Unreadable)?;
    let exports = module.exports().map_err(SplitError::Unreadable)?;
    let own_prefix = format!("{EXPORT_PREFIX}{contract}__");
    let child_prefix = child.map(|child| format!("{EXPORT_PREFIX}{child}__"));

    let mut kept: Vec<Export> = vec![];
    let mut own = 0;
    for export in &exports {
        if let Some(name) = export.name.strip_prefix(&own_prefix) {
            kept.push(export.renamed(name));
            own += 1;
        } else if !export.name.starts_with(EXPORT_PREFIX) {
            kept.push(export.clone());
        }
    }
    if own == 0 {
        return Err(SplitError::NoExports);
    }
    if let Some(child_prefix) = child_prefix {
        for export in &exports {
            let Some(name) = export.name.strip_prefix(&child_prefix) else {
                continue;
            };
            if name == "call" {
                continue;
            }
            if kept.iter().any(|kept| kept.name == name) {
                return Err(SplitError::ChildExportClash(name.to_string()));
            }
            kept.push(export.renamed(name));
        }
    }

    let mut section = uleb(kept.len() as u32);
    for export in &kept {
        section.extend(uleb(export.name.len() as u32));
        section.extend(export.name.as_bytes());
        section.push(export.kind);
        section.extend(uleb(export.index));
    }
    Ok(module.with_section(EXPORT_SECTION, section))
}

/// Why a schema could not be written into a wasm.
#[derive(Debug, PartialEq, Eq)]
pub enum InjectError {
    /// The wasm could not be read.
    Unreadable(String),
    /// The wasm has no schema slot: it was not built with the `odra_split_build` cfg.
    NoSlot,
    /// The slot has a layout this version does not know.
    SlotVersion(u32),
    /// The schema (bytes) does not fit the buffer (capacity).
    TooLarge(usize, usize),
}

/// `wasm` with `schema` written into the schema buffer of its slot.
///
/// Two active data segments are appended: the schema at the buffer's address, and its length at
/// the slot's length field. The host applies data segments in order when it instantiates the
/// module, so they overwrite the zeros the build left there; nothing else changes.
pub fn inject_schema(wasm: &[u8], schema: &[u8]) -> Result<Vec<u8>, InjectError> {
    let module = Module::parse(wasm).map_err(InjectError::Unreadable)?;
    let data = module
        .section(DATA_SECTION)
        .ok_or(InjectError::NoSlot)?
        .to_vec();
    let mut reader = Reader(&data);
    let count = reader.u32().map_err(InjectError::Unreadable)?;
    let segments_start = data.len() - reader.0.len();

    let mut slot = None;
    for _ in 0..count {
        let segment = reader.data_segment().map_err(InjectError::Unreadable)?;
        let (Some(offset), bytes) = segment else {
            continue;
        };
        if let Some(position) = find(bytes, SLOT_MAGIC) {
            if position + SLOT_SIZE > bytes.len() {
                return Err(InjectError::Unreadable(
                    "the schema slot is cut off by the end of its data segment".to_string(),
                ));
            }
            slot = Some((
                offset + position as u32,
                &bytes[position..position + SLOT_SIZE],
            ));
            break;
        }
    }
    let (slot_address, slot) = slot.ok_or(InjectError::NoSlot)?;
    let field = |at: usize| u32::from_le_bytes(slot[at..at + 4].try_into().unwrap());
    let version = field(16);
    if version != SLOT_VERSION {
        return Err(InjectError::SlotVersion(version));
    }
    let (buffer, capacity) = (field(20), field(24) as usize);
    if schema.len() > capacity {
        return Err(InjectError::TooLarge(schema.len(), capacity));
    }

    let mut section = uleb(count + 2);
    section.extend(&data[segments_start..]);
    section.extend(active_segment(buffer, schema));
    section.extend(active_segment(
        slot_address + SLOT_LEN_OFFSET as u32,
        &(schema.len() as u32).to_le_bytes(),
    ));
    let module = Module::parse(&module.with_section(DATA_SECTION, section))
        .map_err(InjectError::Unreadable)?;
    // A DataCount section, when there is one, has to agree with the data section.
    Ok(match module.section(DATA_COUNT_SECTION) {
        Some(_) => module.with_section(DATA_COUNT_SECTION, uleb(count + 2)),
        None => module.bytes,
    })
}

/// A JSON document without the whitespace outside its strings, the keys kept in their order:
/// the schema as written into the wasm (the file stays pretty-printed). The same as the copy
/// `odra-build` embeds in a wasm built per contract.
pub fn minify_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let mut in_string = false;
    let mut escaped = false;
    for c in json.chars() {
        if in_string {
            out.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// An active data segment of memory 0 at `offset`.
fn active_segment(offset: u32, bytes: &[u8]) -> Vec<u8> {
    let mut segment = vec![0x00, 0x41];
    segment.extend(sleb(offset as i32 as i64));
    segment.push(0x0b);
    segment.extend(uleb(bytes.len() as u32));
    segment.extend(bytes);
    segment
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Export {
    name: String,
    kind: u8,
    index: u32,
}

impl Export {
    fn renamed(&self, name: &str) -> Export {
        Export {
            name: name.to_string(),
            ..self.clone()
        }
    }
}

/// A wasm module as its sections, each with its id and the range of its content in `bytes`.
struct Module {
    bytes: Vec<u8>,
    sections: Vec<(u8, std::ops::Range<usize>)>,
}

impl Module {
    fn parse(wasm: &[u8]) -> Result<Module, String> {
        let mut reader = Reader(wasm);
        if reader.bytes(4)? != b"\0asm" {
            return Err("not a wasm module".to_string());
        }
        reader.bytes(4)?;
        let mut sections = vec![];
        while !reader.0.is_empty() {
            let id = reader.byte()?;
            let size = reader.u32()? as usize;
            let start = wasm.len() - reader.0.len();
            reader.bytes(size)?;
            sections.push((id, start..start + size));
        }
        Ok(Module {
            bytes: wasm.to_vec(),
            sections,
        })
    }

    fn section(&self, id: u8) -> Option<&[u8]> {
        self.sections
            .iter()
            .find(|(section, _)| *section == id)
            .map(|(_, range)| &self.bytes[range.clone()])
    }

    fn exports(&self) -> Result<Vec<Export>, String> {
        let Some(section) = self.section(EXPORT_SECTION) else {
            return Ok(vec![]);
        };
        let mut reader = Reader(section);
        let mut exports = vec![];
        for _ in 0..reader.u32()? {
            let len = reader.u32()? as usize;
            let name = std::str::from_utf8(reader.bytes(len)?)
                .map_err(|_| "an export name is not UTF-8".to_string())?
                .to_string();
            let kind = reader.byte()?;
            let index = reader.u32()?;
            exports.push(Export { name, kind, index });
        }
        Ok(exports)
    }

    /// The module with the content of section `id` replaced by `content`.
    fn with_section(&self, id: u8, content: Vec<u8>) -> Vec<u8> {
        let mut out = self.bytes[..8].to_vec();
        for (section, range) in &self.sections {
            out.push(*section);
            if *section == id {
                out.extend(uleb(content.len() as u32));
                out.extend(&content);
            } else {
                out.extend(uleb(range.len() as u32));
                out.extend(&self.bytes[range.clone()]);
            }
        }
        out
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        if count > self.0.len() {
            return Err("the wasm module is truncated".to_string());
        }
        let (head, tail) = self.0.split_at(count);
        self.0 = tail;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.bytes(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a number in the wasm module is too long".to_string())
    }

    fn i32(&mut self) -> Result<i32, String> {
        let mut value = 0i64;
        let mut shift = 0;
        loop {
            let byte = self.byte()?;
            value |= i64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && byte & 0x40 != 0 {
                    value |= -1i64 << shift;
                }
                return Ok(value as i32);
            }
            if shift >= 35 {
                return Err("a number in the wasm module is too long".to_string());
            }
        }
    }

    /// One data segment: its address when it is active with a constant offset, and its bytes.
    fn data_segment(&mut self) -> Result<(Option<u32>, &'a [u8]), String> {
        let flags = self.u32()?;
        let offset = match flags {
            0 => self.offset()?,
            1 => None,
            2 => {
                let memory = self.u32()?;
                let offset = self.offset()?;
                (memory == 0).then_some(offset).flatten()
            }
            _ => return Err(format!("unknown data segment kind {flags}")),
        };
        let len = self.u32()? as usize;
        Ok((offset, self.bytes(len)?))
    }

    /// An offset expression: `i32.const <n> end` gives `Some(n)`, any other expression `None`.
    fn offset(&mut self) -> Result<Option<u32>, String> {
        if self.0.first() == Some(&0x41) {
            self.byte()?;
            let value = self.i32()?;
            if self.byte()? == 0x0b {
                return Ok(Some(value as u32));
            }
            return Err("unexpected offset expression in a data segment".to_string());
        }
        // Another constant expression (a `global.get`, say): skip it to its `end`.
        loop {
            if self.byte()? == 0x0b {
                return Ok(None);
            }
        }
    }
}

fn uleb(mut value: u32) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

fn sleb(mut value: i64) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if (value == 0 && byte & 0x40 == 0) || (value == -1 && byte & 0x40 != 0) {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

#[cfg(test)]
mod tests;
