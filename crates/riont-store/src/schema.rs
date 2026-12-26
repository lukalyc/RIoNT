//! WPILib `structSchema` property parser.
//!
//! Struct-typed NT topics announce their layout in the `structSchema`
//! property, e.g.:
//!
//! ```text
//! Pose2d{Translation2d{x:double, y:double}, Rotation2d{radians:double}}
//! ```
//!
//! [`parse_struct_schema`] flattens that grammar into the ordered leaf
//! `(name, type)` pairs the inspector shows for undecoded struct topics.
//! Nesting is matched brace for brace and arbitrary whitespace between
//! tokens is accepted. Malformed input yields an EMPTY list (never a
//! panic) — callers degrade to showing the raw schema string.

/// One flattened leaf of a struct schema: field name + primitive type
/// (e.g. `radians`, `double`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaLeaf {
    pub name: String,
    pub ty: String,
}

/// Recursion guard for deeply nested (or adversarial) schema strings.
const MAX_DEPTH: usize = 16;

/// Parse a `structSchema` property string into ordered leaf fields.
/// Returns an empty vector when the schema is missing, empty, or
/// malformed — there is no partial credit: a schema we cannot fully
/// parse is no schema at all.
pub fn parse_struct_schema(schema: &str) -> Vec<SchemaLeaf> {
    let mut p = Parser {
        b: schema.as_bytes(),
        i: 0,
    };
    p.skip_ws();
    // Outer wrapper type name (`Pose2d` in the example above): not a leaf.
    if p.take_token().is_empty() {
        return Vec::new();
    }
    p.skip_ws();
    if p.peek() != Some(b'{') {
        return Vec::new();
    }
    p.i += 1;
    let mut out = Vec::new();
    if !p.fields("", &mut out, 1) {
        return Vec::new();
    }
    p.skip_ws();
    // Trailing junk after the closing brace: malformed.
    if p.i != p.b.len() {
        return Vec::new();
    }
    out
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.i += 1;
        }
    }

    /// A token: any run of characters that is not a delimiter
    /// (`,` `{` `}` `:`) or whitespace. Used for both field names and
    /// primitive type names.
    fn take_token(&mut self) -> String {
        let start = self.i;
        while let Some(c) = self.peek() {
            if matches!(c, b',' | b'{' | b'}' | b':' | b' ' | b'\t' | b'\r' | b'\n') {
                break;
            }
            self.i += 1;
        }
        String::from_utf8_lossy(&self.b[start..self.i]).into_owned()
    }

    /// Parse fields until the matching `}` (consumed). `depth` bounds
    /// recursion; a false return means malformed. `prefix` (empty at the
    /// top level) is the dotted path of the enclosing nested structs, so
    /// leaves read `angle.radians` instead of a bare `radians` — nested
    /// struct field names are context, not throwaway wrappers.
    fn fields(&mut self, prefix: &str, out: &mut Vec<SchemaLeaf>, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        loop {
            self.skip_ws();
            let name = self.take_token();
            if name.is_empty() {
                return false;
            }
            self.skip_ws();
            match self.peek() {
                // Nested struct field: recurse into its fields, with the
                // field name prefixed onto the children.
                Some(b'{') => {
                    self.i += 1;
                    let nested = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}.{name}")
                    };
                    if !self.fields(&nested, out, depth + 1) {
                        return false;
                    }
                }
                // Leaf field: `name:type`. The type may itself name a
                // nested struct (`angle:Rotation2d{radians:double}`) —
                // then recurse instead of stopping at the token; the
                // innermost leaf name is what gets flattened out.
                Some(b':') => {
                    self.i += 1;
                    self.skip_ws();
                    let ty = self.take_token();
                    if ty.is_empty() {
                        return false;
                    }
                    self.skip_ws();
                    if self.peek() == Some(b'{') {
                        self.i += 1;
                        let nested = if prefix.is_empty() {
                            name.clone()
                        } else {
                            format!("{prefix}.{name}")
                        };
                        if !self.fields(&nested, out, depth + 1) {
                            return false;
                        }
                    } else {
                        let name = if prefix.is_empty() {
                            name
                        } else {
                            format!("{prefix}.{name}")
                        };
                        out.push(SchemaLeaf { name, ty });
                    }
                }
                _ => return false,
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return true;
                }
                _ => return false,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// WPILib semicolon-delimited struct IDL parser & dynamic binary decoder
// ---------------------------------------------------------------------------

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

/// Maximum fixed array length allowed in a WPILib struct schema (guards
/// against adversarial schemas causing huge allocations).
const MAX_ARRAY_LEN: usize = 64;

/// Maximum number of elements decoded for struct arrays (`struct:<Name>[]`).
const MAX_DECODE_ARRAY_ELEMS: usize = 4;

/// WPILib semicolon-delimited struct field type (`wpiutil/doc/struct.adoc`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WpilibType {
    Bool,
    Char,
    Int8,
    Int16,
    Int32,
    Int64,
    Uint8,
    Uint16,
    Uint32,
    Uint64,
    Float32,
    Float64,
    Struct(String),
}

impl WpilibType {
    fn byte_size_primitive(&self) -> Option<usize> {
        match self {
            WpilibType::Bool | WpilibType::Char | WpilibType::Int8 | WpilibType::Uint8 => Some(1),
            WpilibType::Int16 | WpilibType::Uint16 => Some(2),
            WpilibType::Int32 | WpilibType::Uint32 | WpilibType::Float32 => Some(4),
            WpilibType::Int64 | WpilibType::Uint64 | WpilibType::Float64 => Some(8),
            WpilibType::Struct(_) => None,
        }
    }

    fn is_integer(&self) -> bool {
        matches!(
            self,
            WpilibType::Int8
                | WpilibType::Int16
                | WpilibType::Int32
                | WpilibType::Int64
                | WpilibType::Uint8
                | WpilibType::Uint16
                | WpilibType::Uint32
                | WpilibType::Uint64
        )
    }

    fn is_signed_int(&self) -> bool {
        matches!(
            self,
            WpilibType::Int8 | WpilibType::Int16 | WpilibType::Int32 | WpilibType::Int64
        )
    }

    fn bitfield_storage_bytes(&self) -> Option<usize> {
        match self {
            WpilibType::Bool | WpilibType::Int8 | WpilibType::Uint8 => Some(1),
            WpilibType::Int16 | WpilibType::Uint16 => Some(2),
            WpilibType::Int32 | WpilibType::Uint32 => Some(4),
            WpilibType::Int64 | WpilibType::Uint64 => Some(8),
            _ => None,
        }
    }

    fn max_bit_width(&self) -> Option<u8> {
        match self {
            WpilibType::Bool => Some(1),
            WpilibType::Int8 | WpilibType::Uint8 => Some(8),
            WpilibType::Int16 | WpilibType::Uint16 => Some(16),
            WpilibType::Int32 | WpilibType::Uint32 => Some(32),
            WpilibType::Int64 | WpilibType::Uint64 => Some(64),
            _ => None,
        }
    }
}

/// One field declaration inside a WPILib semicolon-delimited struct schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WpilibField {
    pub name: String,
    pub ty: WpilibType,
    pub array_len: Option<usize>,
    pub bit_width: Option<u8>,
    pub enum_values: Vec<(i64, String)>,
}

/// Parse a WPILib semicolon-delimited C-like struct schema (e.g.
/// `Translation2d translation;Rotation2d rotation`).
/// Returns `None` on empty or malformed input; never panics.
pub fn parse_wpilib_schema(src: &str) -> Option<Vec<WpilibField>> {
    let mut p = IdlParser {
        b: src.as_bytes(),
        i: 0,
    };
    let mut fields = Vec::new();
    p.skip_ws();
    p.peek()?;
    loop {
        p.skip_ws();
        let field = p.parse_field()?;
        fields.push(field);
        p.skip_ws();
        match p.peek() {
            Some(b';') => {
                p.i += 1;
                p.skip_ws();
                if p.peek().is_none() {
                    break;
                }
            }
            None => break,
            Some(_) => return None,
        }
    }
    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

struct IdlParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> IdlParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.i += 1;
        }
    }

    fn take_ident(&mut self) -> Option<String> {
        let start = self.i;
        let first = self.peek()?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        self.i += 1;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' {
                self.i += 1;
            } else {
                break;
            }
        }
        Some(String::from_utf8_lossy(&self.b[start..self.i]).into_owned())
    }

    fn parse_usize(&mut self) -> Option<usize> {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.i += 1;
            } else {
                break;
            }
        }
        if self.i == start {
            return None;
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()?
            .parse::<usize>()
            .ok()
    }

    fn parse_i64(&mut self) -> Option<i64> {
        let start = self.i;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.i += 1;
        }
        let num_start = self.i;
        if self.b.get(self.i..self.i + 2) == Some(b"0x")
            || self.b.get(self.i..self.i + 2) == Some(b"0X")
        {
            self.i += 2;
            let hex_start = self.i;
            while let Some(c) = self.peek() {
                if c.is_ascii_hexdigit() {
                    self.i += 1;
                } else {
                    break;
                }
            }
            if self.i == hex_start {
                return None;
            }
            let neg = self.b[start] == b'-';
            let hex = std::str::from_utf8(&self.b[hex_start..self.i]).ok()?;
            let mag = u64::from_str_radix(hex, 16).ok()?;
            if neg {
                if mag == (i64::MAX as u64) + 1 {
                    Some(i64::MIN)
                } else {
                    i64::try_from(mag).ok().map(|v| -v)
                }
            } else {
                i64::try_from(mag).ok()
            }
        } else {
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    self.i += 1;
                } else {
                    break;
                }
            }
            if self.i == num_start {
                return None;
            }
            std::str::from_utf8(&self.b[start..self.i])
                .ok()?
                .parse::<i64>()
                .ok()
        }
    }

    fn parse_enum_values(&mut self) -> Option<Vec<(i64, String)>> {
        if self.peek() != Some(b'{') {
            return None;
        }
        self.i += 1;
        let mut values = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.i += 1;
                break;
            }
            let name = self.take_ident()?;
            self.skip_ws();
            if self.peek() != Some(b'=') {
                return None;
            }
            self.i += 1;
            self.skip_ws();
            let val = self.parse_i64()?;
            values.push((val, name));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                _ => return None,
            }
        }
        if values.is_empty() {
            None
        } else {
            Some(values)
        }
    }

    fn parse_type_token(tok: String) -> WpilibType {
        match tok.as_str() {
            "bool" => WpilibType::Bool,
            "char" => WpilibType::Char,
            "int8" => WpilibType::Int8,
            "int16" => WpilibType::Int16,
            "int32" => WpilibType::Int32,
            "int64" => WpilibType::Int64,
            "uint8" => WpilibType::Uint8,
            "uint16" => WpilibType::Uint16,
            "uint32" => WpilibType::Uint32,
            "uint64" => WpilibType::Uint64,
            "float" | "float32" => WpilibType::Float32,
            "double" | "float64" => WpilibType::Float64,
            _ => WpilibType::Struct(tok),
        }
    }

    fn parse_field(&mut self) -> Option<WpilibField> {
        let mut enum_values = Vec::new();
        let mut tok = self.take_ident()?;
        if tok == "enum" {
            self.skip_ws();
            if self.peek() == Some(b'{') {
                enum_values = self.parse_enum_values()?;
                self.skip_ws();
                tok = self.take_ident()?;
                if tok == "enum" {
                    self.skip_ws();
                    tok = self.take_ident()?;
                }
            } else {
                tok = self.take_ident()?;
            }
            let ty = Self::parse_type_token(tok);
            if !ty.is_integer() {
                return None;
            }
            return self.finish_field(ty, enum_values);
        }
        let ty = Self::parse_type_token(tok);
        self.finish_field(ty, enum_values)
    }

    fn finish_field(
        &mut self,
        ty: WpilibType,
        enum_values: Vec<(i64, String)>,
    ) -> Option<WpilibField> {
        self.skip_ws();
        let name = self.take_ident()?;
        self.skip_ws();
        let mut array_len = None;
        let mut bit_width = None;
        match self.peek() {
            Some(b'[') => {
                self.i += 1;
                self.skip_ws();
                let n = self.parse_usize()?;
                if n == 0 || n > MAX_ARRAY_LEN {
                    return None;
                }
                self.skip_ws();
                if self.peek() != Some(b']') {
                    return None;
                }
                self.i += 1;
                array_len = Some(n);
            }
            Some(b':') => {
                self.i += 1;
                self.skip_ws();
                let w = self.parse_usize()?;
                let max_w = ty.max_bit_width()?;
                if w == 0 || w > max_w as usize || w > 64 {
                    return None;
                }
                bit_width = Some(w as u8);
            }
            _ => {}
        }
        Some(WpilibField {
            name,
            ty,
            array_len,
            bit_width,
            enum_values,
        })
    }
}

/// Pre-seeded canonical WPILib struct schemas used before or without
/// server-advertised `/.schema/struct:<Name>` topics.
pub fn builtin_wpilib_schemas() -> BTreeMap<String, Vec<WpilibField>> {
    const BUILTINS: &[(&str, &str)] = &[
        ("Translation2d", "double x;double y"),
        ("Rotation2d", "double value"),
        ("Pose2d", "Translation2d translation;Rotation2d rotation"),
        ("Translation3d", "double x;double y;double z"),
        ("Quaternion", "double w;double x;double y;double z"),
        ("Rotation3d", "Quaternion q"),
        ("Pose3d", "Translation3d translation;Rotation3d rotation"),
        ("Twist2d", "double dx;double dy;double dtheta"),
        ("ChassisSpeeds", "double vx;double vy;double omega"),
        ("SwerveModuleState", "double speed;Rotation2d angle"),
        ("SwerveModulePosition", "double distance;Rotation2d angle"),
    ];
    let mut map = BTreeMap::new();
    for &(name, src) in BUILTINS {
        if let Some(fields) = parse_wpilib_schema(src) {
            map.insert(name.to_string(), fields);
        }
    }
    map
}

/// Decode a WPILib binary struct payload (`struct:<Name>` or `struct:<Name>[]`)
/// using `schemas`. Returns flattened `(dotted_path, formatted_value)` pairs.
///
/// Requires an exact byte-size match for single structs (or a non-empty exact
/// multiple of element size for arrays). Returns `None` on unknown type,
/// cycle, excessive nesting depth, or size mismatch.
pub fn decode_dynamic_struct(
    type_str: &str,
    bytes: &[u8],
    schemas: &BTreeMap<String, Vec<WpilibField>>,
) -> Option<Vec<(String, String)>> {
    let rest = type_str.strip_prefix("struct:")?;
    let mut memo = HashMap::new();
    let mut visited = Vec::new();
    if let Some(elem_name) = rest.strip_suffix("[]") {
        let (elem_size, _) = struct_byte_size(elem_name, schemas, &mut visited, &mut memo, 0)?;
        if elem_size == 0 || bytes.is_empty() || !bytes.len().is_multiple_of(elem_size) {
            return None;
        }
        let count = bytes.len() / elem_size;
        let mut ctx = DecodeCtx {
            schemas,
            visited: Vec::new(),
            memo: &mut memo,
            out: Vec::new(),
        };
        for idx in 0..count.min(MAX_DECODE_ARRAY_ELEMS) {
            let chunk = &bytes[idx * elem_size..(idx + 1) * elem_size];
            let prefix = format!("[{idx}]");
            decode_struct_fields(elem_name, chunk, &prefix, 0, &mut ctx)?;
        }
        if count > MAX_DECODE_ARRAY_ELEMS {
            ctx.out.push((
                "\u{2026}".to_string(),
                format!("+{} more elements", count - MAX_DECODE_ARRAY_ELEMS),
            ));
        }
        Some(ctx.out)
    } else {
        let (expected, _) = struct_byte_size(rest, schemas, &mut visited, &mut memo, 0)?;
        if bytes.len() != expected {
            return None;
        }
        let mut ctx = DecodeCtx {
            schemas,
            visited: Vec::new(),
            memo: &mut memo,
            out: Vec::new(),
        };
        decode_struct_fields(rest, bytes, "", 0, &mut ctx)?;
        Some(ctx.out)
    }
}

struct DecodeCtx<'a, 'm> {
    schemas: &'a BTreeMap<String, Vec<WpilibField>>,
    visited: Vec<&'a str>,
    memo: &'m mut HashMap<&'a str, (usize, usize)>,
    out: Vec<(String, String)>,
}

fn struct_byte_size<'a>(
    name: &'a str,
    schemas: &'a BTreeMap<String, Vec<WpilibField>>,
    visited: &mut Vec<&'a str>,
    memo: &mut HashMap<&'a str, (usize, usize)>,
    depth: usize,
) -> Option<(usize, usize)> {
    if depth > MAX_DEPTH || visited.contains(&name) {
        return None;
    }
    if let Some(&(size, sub_depth)) = memo.get(name) {
        return (depth + sub_depth <= MAX_DEPTH).then_some((size, sub_depth));
    }
    let fields = schemas.get(name)?;
    if fields.is_empty() {
        return None;
    }
    visited.push(name);
    let mut total = 0usize;
    let mut max_sub_depth = 0usize;
    let mut active_bf: Option<(usize, u8)> = None;
    for field in fields {
        if let Some(bw) = field.bit_width {
            let storage = field.ty.bitfield_storage_bytes()?;
            let max_bits = (storage * 8) as u8;
            match active_bf {
                Some((prev_storage, used))
                    if prev_storage == storage
                        && used.checked_add(bw).is_some_and(|s| s <= max_bits) =>
                {
                    active_bf = Some((storage, used + bw));
                }
                Some((prev_storage, _)) => {
                    total = total.checked_add(prev_storage)?;
                    active_bf = Some((storage, bw));
                }
                None => {
                    active_bf = Some((storage, bw));
                }
            }
            continue;
        }
        if let Some((prev_storage, _)) = active_bf.take() {
            total = total.checked_add(prev_storage)?;
        }
        let unit = match &field.ty {
            WpilibType::Struct(sub) => {
                let (sub_size, sub_depth) =
                    struct_byte_size(sub.as_str(), schemas, visited, memo, depth + 1)?;
                max_sub_depth = max_sub_depth.max(sub_depth + 1);
                sub_size
            }
            prim => prim.byte_size_primitive()?,
        };
        let count = field.array_len.unwrap_or(1);
        total = total.checked_add(unit.checked_mul(count)?)?;
    }
    if let Some((prev_storage, _)) = active_bf.take() {
        total = total.checked_add(prev_storage)?;
    }
    visited.pop();
    memo.insert(name, (total, max_sub_depth));
    Some((total, max_sub_depth))
}

fn decode_struct_fields<'a>(
    name: &'a str,
    bytes: &[u8],
    prefix: &str,
    depth: usize,
    ctx: &mut DecodeCtx<'a, '_>,
) -> Option<()> {
    if depth > MAX_DEPTH || ctx.visited.contains(&name) {
        return None;
    }
    let fields = ctx.schemas.get(name)?;
    ctx.visited.push(name);
    let mut offset = 0usize;
    let mut active_bf: Option<(usize, usize, u8)> = None; // (word_offset, storage_bytes, bits_used)

    for field in fields {
        let path = join_path(prefix, &field.name);
        if let Some(bw) = field.bit_width {
            let storage = field.ty.bitfield_storage_bytes()?;
            let max_bits = (storage * 8) as u8;
            let (word_off, shift) = match active_bf {
                Some((wo, prev_storage, used))
                    if prev_storage == storage
                        && used.checked_add(bw).is_some_and(|s| s <= max_bits) =>
                {
                    active_bf = Some((wo, storage, used + bw));
                    (wo, used)
                }
                Some((wo, prev_storage, _)) => {
                    let next_off = wo.checked_add(prev_storage)?;
                    active_bf = Some((next_off, storage, bw));
                    (next_off, 0)
                }
                None => {
                    active_bf = Some((offset, storage, bw));
                    (offset, 0)
                }
            };
            let slice = bytes.get(word_off..word_off.checked_add(storage)?)?;
            let word = read_le_uint(slice)?;
            let mask = if bw == 64 { u64::MAX } else { (1u64 << bw) - 1 };
            let raw = (word >> shift) & mask;
            let formatted = if field.ty == WpilibType::Bool {
                if raw != 0 { "true" } else { "false" }.to_string()
            } else if field.ty.is_signed_int() {
                let signed = if bw == 64 {
                    raw as i64
                } else {
                    let shift_amt = 64 - bw;
                    ((raw << shift_amt) as i64) >> shift_amt
                };
                format_int_or_enum(signed, &field.enum_values)
            } else {
                format_uint_or_enum(raw, &field.enum_values)
            };
            ctx.out.push((path, formatted));
            continue;
        }

        if let Some((wo, prev_storage, _)) = active_bf.take() {
            offset = wo.checked_add(prev_storage)?;
        }

        if field.ty == WpilibType::Char {
            if let Some(len) = field.array_len {
                let slice = bytes.get(offset..offset.checked_add(len)?)?;
                let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                let raw = String::from_utf8_lossy(&slice[..end]);
                let mut s = String::with_capacity(raw.len());
                for c in raw.chars() {
                    if c.is_control() {
                        let _ = write!(s, "\\x{:02x}", c as u32);
                    } else {
                        s.push(c);
                    }
                }
                ctx.out.push((path, format!("\"{s}\"")));
                offset += len;
                continue;
            }
        }

        match &field.ty {
            WpilibType::Struct(sub) => {
                let (elem_size, _) = struct_byte_size(
                    sub.as_str(),
                    ctx.schemas,
                    &mut ctx.visited,
                    ctx.memo,
                    depth + 1,
                )?;
                if let Some(len) = field.array_len {
                    for idx in 0..len.min(MAX_DECODE_ARRAY_ELEMS) {
                        let start = offset.checked_add(idx.checked_mul(elem_size)?)?;
                        let chunk = bytes.get(start..start.checked_add(elem_size)?)?;
                        let elem_path = format!("{path}[{idx}]");
                        decode_struct_fields(sub.as_str(), chunk, &elem_path, depth + 1, ctx)?;
                    }
                    if len > MAX_DECODE_ARRAY_ELEMS {
                        ctx.out.push((
                            format!("{path}.\u{2026}"),
                            format!("+{} more elements", len - MAX_DECODE_ARRAY_ELEMS),
                        ));
                    }
                    offset = offset.checked_add(elem_size.checked_mul(len)?)?;
                } else {
                    let chunk = bytes.get(offset..offset.checked_add(elem_size)?)?;
                    decode_struct_fields(sub.as_str(), chunk, &path, depth + 1, ctx)?;
                    offset += elem_size;
                }
            }
            prim => {
                let unit = prim.byte_size_primitive()?;
                if let Some(len) = field.array_len {
                    let mut elems = Vec::with_capacity(len.min(16));
                    for idx in 0..len {
                        let start = offset.checked_add(idx.checked_mul(unit)?)?;
                        let slice = bytes.get(start..start.checked_add(unit)?)?;
                        if idx < 16 {
                            elems.push(decode_primitive(prim, slice, &field.enum_values)?);
                        }
                    }
                    if len > 16 {
                        elems.push(format!("+{} more", len - 16));
                    }
                    ctx.out.push((path, format!("[{}]", elems.join(", "))));
                    offset = offset.checked_add(unit.checked_mul(len)?)?;
                } else {
                    let slice = bytes.get(offset..offset.checked_add(unit)?)?;
                    let formatted = decode_primitive(prim, slice, &field.enum_values)?;
                    ctx.out.push((path, formatted));
                    offset += unit;
                }
            }
        }
    }

    ctx.visited.pop();
    Some(())
}

fn join_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}.{name}")
    }
}

fn read_le_uint(slice: &[u8]) -> Option<u64> {
    match slice.len() {
        1 => Some(slice[0] as u64),
        2 => Some(u16::from_le_bytes(slice.try_into().ok()?) as u64),
        4 => Some(u32::from_le_bytes(slice.try_into().ok()?) as u64),
        8 => Some(u64::from_le_bytes(slice.try_into().ok()?)),
        _ => None,
    }
}

fn decode_primitive(
    ty: &WpilibType,
    slice: &[u8],
    enum_values: &[(i64, String)],
) -> Option<String> {
    match ty {
        WpilibType::Bool => Some(if slice[0] != 0 { "true" } else { "false" }.to_string()),
        WpilibType::Char => {
            let b = slice[0];
            if b.is_ascii_graphic() || b == b' ' {
                Some(format!("'{}'", b as char))
            } else {
                Some(format!("0x{b:02x}"))
            }
        }
        WpilibType::Int8 => Some(format_int_or_enum(
            i8::from_le_bytes(slice.try_into().ok()?) as i64,
            enum_values,
        )),
        WpilibType::Int16 => Some(format_int_or_enum(
            i16::from_le_bytes(slice.try_into().ok()?) as i64,
            enum_values,
        )),
        WpilibType::Int32 => Some(format_int_or_enum(
            i32::from_le_bytes(slice.try_into().ok()?) as i64,
            enum_values,
        )),
        WpilibType::Int64 => Some(format_int_or_enum(
            i64::from_le_bytes(slice.try_into().ok()?),
            enum_values,
        )),
        WpilibType::Uint8 => Some(format_uint_or_enum(slice[0] as u64, enum_values)),
        WpilibType::Uint16 => Some(format_uint_or_enum(
            u16::from_le_bytes(slice.try_into().ok()?) as u64,
            enum_values,
        )),
        WpilibType::Uint32 => Some(format_uint_or_enum(
            u32::from_le_bytes(slice.try_into().ok()?) as u64,
            enum_values,
        )),
        WpilibType::Uint64 => Some(format_uint_or_enum(
            u64::from_le_bytes(slice.try_into().ok()?),
            enum_values,
        )),
        WpilibType::Float32 => Some(format_float(
            f32::from_le_bytes(slice.try_into().ok()?) as f64
        )),
        WpilibType::Float64 => Some(format_float(f64::from_le_bytes(slice.try_into().ok()?))),
        WpilibType::Struct(_) => None,
    }
}

fn format_int_or_enum(val: i64, enum_values: &[(i64, String)]) -> String {
    if let Some((_, name)) = enum_values.iter().find(|(v, _)| *v == val) {
        name.clone()
    } else {
        val.to_string()
    }
}

fn format_uint_or_enum(val: u64, enum_values: &[(i64, String)]) -> String {
    if let Ok(signed) = i64::try_from(val) {
        if let Some((_, name)) = enum_values.iter().find(|(v, _)| *v == signed) {
            return name.clone();
        }
    }
    val.to_string()
}

fn format_float(v: f64) -> String {
    if !v.is_finite() {
        format!("{v}")
    } else if v.abs() >= 1_000_000.0 || (v != 0.0 && v.abs() < 0.001) {
        format!("{v:.3e}")
    } else {
        format!("{v:.4}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(v: &[(&str, &str)]) -> Vec<SchemaLeaf> {
        v.iter()
            .map(|(n, t)| SchemaLeaf {
                name: n.to_string(),
                ty: t.to_string(),
            })
            .collect()
    }

    #[test]
    fn flat_schema_parses() {
        let out = parse_struct_schema("Point{x:double, y:double}");
        assert_eq!(out, leaves(&[("x", "double"), ("y", "double")]));
    }

    #[test]
    fn nested_schema_flattens_in_order() {
        let out = parse_struct_schema(
            "Pose2d{Translation2d{x:double, y:double}, Rotation2d{radians:double}}",
        );
        assert_eq!(
            out,
            leaves(&[
                ("Translation2d.x", "double"),
                ("Translation2d.y", "double"),
                ("Rotation2d.radians", "double"),
            ])
        );
    }

    #[test]
    fn nested_then_leaf_mixes() {
        // Real WPILib SwerveModuleState shape: struct field then leaf.
        let out = parse_struct_schema(
            "SwerveModuleState{angle:Rotation2d{radians:double}, \
             speedMetersPerSecond:double}",
        );
        assert_eq!(
            out,
            leaves(&[
                ("angle.radians", "double"),
                ("speedMetersPerSecond", "double")
            ])
        );
    }

    #[test]
    fn whitespace_variants_parse() {
        let out = parse_struct_schema(
            "Pose2d { Translation2d { x:double ,  y:double } ,\n\t \
             Rotation2d{ radians : double } }",
        );
        assert_eq!(
            out,
            leaves(&[
                ("Translation2d.x", "double"),
                ("Translation2d.y", "double"),
                ("Rotation2d.radians", "double"),
            ])
        );
    }

    #[test]
    fn non_double_types_parse() {
        let out = parse_struct_schema("S{ok:boolean, id:int64, note:char, temp:float, raw:uint8}");
        assert_eq!(
            out,
            leaves(&[
                ("ok", "boolean"),
                ("id", "int64"),
                ("note", "char"),
                ("temp", "float"),
                ("raw", "uint8"),
            ])
        );
    }

    #[test]
    fn single_leaf_schema_parses() {
        assert_eq!(
            parse_struct_schema("Angle{radians:double}"),
            leaves(&[("radians", "double")])
        );
    }

    #[test]
    fn malformed_missing_brace_is_empty() {
        assert!(parse_struct_schema("x:double, y:double").is_empty());
    }

    #[test]
    fn malformed_missing_colon_is_empty() {
        assert!(parse_struct_schema("S{x double, y:double}").is_empty());
    }

    #[test]
    fn malformed_unbalanced_braces_are_empty() {
        assert!(parse_struct_schema("S{x:double, y:double").is_empty());
        assert!(parse_struct_schema("S{x:double}}").is_empty());
    }

    #[test]
    fn malformed_trailing_junk_is_empty() {
        assert!(parse_struct_schema("S{x:double} garbage").is_empty());
    }

    #[test]
    fn malformed_empty_and_garbage_are_empty() {
        assert!(parse_struct_schema("").is_empty());
        assert!(parse_struct_schema("   ").is_empty());
        assert!(parse_struct_schema("{}").is_empty());
        assert!(parse_struct_schema("S{}").is_empty());
        assert!(parse_struct_schema("S{x:}").is_empty());
        assert!(parse_struct_schema("S{,}").is_empty());
        assert!(parse_struct_schema("S{x:double,,y:double}").is_empty());
    }

    #[test]
    fn deep_nesting_bounded_not_panicking() {
        let mut s = String::new();
        for _ in 0..64 {
            s.push_str("N{a:");
        }
        for _ in 0..64 {
            s.push_str("double}");
        }
        // Past MAX_DEPTH the schema is refused, never a stack overflow.
        assert!(parse_struct_schema(&s).is_empty());
    }

    // ---- WPILib semicolon-delimited IDL + dynamic decoder tests ----------

    #[test]
    fn wpilib_schema_parses_primitives_nested_and_trailing_semicolon() {
        let fields = parse_wpilib_schema(
            "bool ok; char ch; int8 i8; int16 i16; int32 i32; int64 i64; \
             uint8 u8; uint16 u16; uint32 u32; uint64 u64; \
             float f; float32 f32; double d; float64 f64; Translation2d pos;",
        )
        .expect("valid schema");
        assert_eq!(fields.len(), 15);
        assert_eq!(fields[0].ty, WpilibType::Bool);
        assert_eq!(fields[1].ty, WpilibType::Char);
        assert_eq!(fields[2].ty, WpilibType::Int8);
        assert_eq!(fields[3].ty, WpilibType::Int16);
        assert_eq!(fields[4].ty, WpilibType::Int32);
        assert_eq!(fields[5].ty, WpilibType::Int64);
        assert_eq!(fields[6].ty, WpilibType::Uint8);
        assert_eq!(fields[7].ty, WpilibType::Uint16);
        assert_eq!(fields[8].ty, WpilibType::Uint32);
        assert_eq!(fields[9].ty, WpilibType::Uint64);
        assert_eq!(fields[10].ty, WpilibType::Float32);
        assert_eq!(fields[11].ty, WpilibType::Float32);
        assert_eq!(fields[12].ty, WpilibType::Float64);
        assert_eq!(fields[13].ty, WpilibType::Float64);
        assert_eq!(fields[14].ty, WpilibType::Struct("Translation2d".into()));
        assert_eq!(fields[14].name, "pos");
    }

    #[test]
    fn wpilib_schema_parses_arrays_enums_and_bitfields() {
        let fields = parse_wpilib_schema(
            "char label[8]; \
             enum { Idle=0, Running=1, Fault=-1, } int8 mode; \
             enum uint8 raw_enum; \
             enum { A=0, B=1 } enum uint8 prefixed_enum; \
             uint8 lo:3; uint8 hi:5; \
             bool flag:1",
        )
        .expect("valid schema");
        assert_eq!(fields[0].array_len, Some(8));
        assert_eq!(
            fields[1].enum_values,
            vec![
                (0, "Idle".into()),
                (1, "Running".into()),
                (-1, "Fault".into())
            ]
        );
        assert_eq!(fields[2].ty, WpilibType::Uint8);
        assert!(fields[2].enum_values.is_empty());
        assert_eq!(fields[3].ty, WpilibType::Uint8);
        assert_eq!(
            fields[3].enum_values,
            vec![(0, "A".into()), (1, "B".into())]
        );
        assert_eq!(fields[4].bit_width, Some(3));
        assert_eq!(fields[5].bit_width, Some(5));
        assert_eq!(fields[6].bit_width, Some(1));
    }

    #[test]
    fn wpilib_schema_rejects_malformed_inputs() {
        for bad in [
            "",
            "   ",
            ";",
            "double",
            "double x;;double y",
            "123 x",
            "double 123",
            "int32 a[0]",
            "int32 a[65]",
            "int32 a[abc]",
            "int32 a[4",
            "uint8 x:0",
            "uint8 x:9",
            "uint16 x:17",
            "uint32 x:33",
            "uint64 x:65",
            "bool x:2",
            "double x:4",
            "char x:4",
            "Translation2d x:4",
            "uint8 x[2]:4",
            "uint8 x:4[2]",
            "enum {} uint8 x",
            "enum { A=0 } double x",
            "enum { A=0 } uint8",
            "enum { A=xyz } uint8 x",
            "enum foo",
            "double x trailing",
        ] {
            assert!(
                parse_wpilib_schema(bad).is_none(),
                "expected None for malformed schema: {bad:?}"
            );
        }
    }

    #[test]
    fn dynamic_decode_nested_pose2d_and_size_mismatch() {
        let schemas = builtin_wpilib_schemas();
        let mut b = Vec::new();
        b.extend_from_slice(&1.5f64.to_le_bytes());
        b.extend_from_slice(&(-2.25f64).to_le_bytes());
        b.extend_from_slice(&0.5f64.to_le_bytes());
        let rows = decode_dynamic_struct("struct:Pose2d", &b, &schemas).expect("decode pose2d");
        assert_eq!(
            rows,
            vec![
                ("translation.x".into(), "1.5000".into()),
                ("translation.y".into(), "-2.2500".into()),
                ("rotation.value".into(), "0.5000".into()),
            ]
        );
        // 24 bytes for 16-byte SwerveModuleState MUST return None (preserves legacy fallback).
        assert!(decode_dynamic_struct("struct:SwerveModuleState", &b, &schemas).is_none());
        assert!(decode_dynamic_struct("struct:Pose2d", &b[..23], &schemas).is_none());
        assert!(decode_dynamic_struct("struct:Unknown", &b, &schemas).is_none());
    }

    #[test]
    fn dynamic_decode_char_array_enum_and_bitfields() {
        let mut schemas = builtin_wpilib_schemas();
        let schema = parse_wpilib_schema(
            "char name[6]; \
             enum { Off=0, On=1, Err=-1 } int8 state; \
             uint8 a:3; uint8 b:5; \
             uint8 c:4; uint16 d:12; \
             int8 s:4",
        )
        .unwrap();
        schemas.insert("Packet".into(), schema);

        // Layout:
        // name[6]: "hi\0\0\0\0" (6 B)
        // state: -1i8 = 0xFF (1 B)
        // a:3 + b:5 share 1 B: a=5 (0b101), b=19 (0b10011) -> 0b10011_101 = 0x9D
        // c:4 takes 1 B (next is uint16, different storage size): c=9 = 0x09
        // d:12 takes 2 B LE: d=0x0ABC -> [0xBC, 0x0A]
        // s:4 takes 1 B: 0x0F -> sign-extended -1
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"hi\0\0\0\0");
        bytes.push((-1i8) as u8);
        bytes.push((19u8 << 3) | 5u8);
        bytes.push(9u8);
        bytes.extend_from_slice(&0x0ABCu16.to_le_bytes());
        bytes.push(0x0Fu8);

        let rows = decode_dynamic_struct("struct:Packet", &bytes, &schemas).expect("decode");
        assert_eq!(
            rows,
            vec![
                ("name".into(), "\"hi\"".into()),
                ("state".into(), "Err".into()),
                ("a".into(), "5".into()),
                ("b".into(), "19".into()),
                ("c".into(), "9".into()),
                ("d".into(), format!("{}", 0x0ABC)),
                ("s".into(), "-1".into()),
            ]
        );
    }

    #[test]
    fn dynamic_decode_struct_array_truncates_after_four() {
        let schemas = builtin_wpilib_schemas();
        let mut bytes = Vec::new();
        for i in 0..5 {
            bytes.extend_from_slice(&(i as f64).to_le_bytes()); // speed
            bytes.extend_from_slice(&(0.25f64 * i as f64).to_le_bytes()); // angle
        }
        let rows = decode_dynamic_struct("struct:SwerveModuleState[]", &bytes, &schemas)
            .expect("decode array");
        assert_eq!(rows.len(), 9); // 4 * 2 fields + ellipsis row
        assert_eq!(rows[0], ("[0].speed".into(), "0.0000".into()));
        assert_eq!(rows[1], ("[0].angle.value".into(), "0.0000".into()));
        assert_eq!(rows[6], ("[3].speed".into(), "3.0000".into()));
        assert_eq!(rows[7], ("[3].angle.value".into(), "0.7500".into()));
        assert_eq!(rows[8], ("\u{2026}".into(), "+1 more elements".into()));

        assert!(decode_dynamic_struct("struct:SwerveModuleState[]", &[], &schemas).is_none());
        assert!(
            decode_dynamic_struct("struct:SwerveModuleState[]", &bytes[..24], &schemas).is_none()
        );
    }

    #[test]
    fn dynamic_decode_rejects_cycles_and_deep_nesting() {
        let mut schemas = BTreeMap::new();
        schemas.insert("A".into(), parse_wpilib_schema("B b").unwrap());
        schemas.insert("B".into(), parse_wpilib_schema("A a").unwrap());
        assert!(decode_dynamic_struct("struct:A", &[0u8; 8], &schemas).is_none());

        let mut deep = BTreeMap::new();
        for i in 0..20 {
            deep.insert(
                format!("N{i}"),
                parse_wpilib_schema(&format!("N{} next", i + 1)).unwrap(),
            );
        }
        deep.insert("N20".into(), parse_wpilib_schema("uint8 x").unwrap());
        assert!(decode_dynamic_struct("struct:N0", &[0u8; 1], &deep).is_none());
    }

    #[test]
    fn dynamic_decode_char_array_escapes_control_chars() {
        let mut schemas = BTreeMap::new();
        schemas.insert("Msg".into(), parse_wpilib_schema("char text[8]").unwrap());
        let rows = decode_dynamic_struct("struct:Msg", b"a\nb\x1bc\x7f\0\0", &schemas)
            .expect("decode msg");
        assert_eq!(rows, vec![("text".into(), "\"a\\x0ab\\x1bc\\x7f\"".into())]);
    }

    #[test]
    fn struct_byte_size_memoizes_diamond_dag_and_enforces_depth_limit() {
        let mut dag = BTreeMap::new();
        for i in 0..14 {
            let next = format!("N{}", i + 1);
            dag.insert(
                format!("N{i}"),
                parse_wpilib_schema(&format!("{next} a;{next} b;{next} c;{next} d")).unwrap(),
            );
        }
        dag.insert("N14".into(), parse_wpilib_schema("uint8 x").unwrap());

        let mut visited = Vec::new();
        let mut memo = HashMap::new();
        assert_eq!(
            struct_byte_size("N0", &dag, &mut visited, &mut memo, 0),
            Some((4usize.pow(14), 14))
        );
        assert!(decode_dynamic_struct("struct:N0", &[0u8; 1], &dag).is_none());

        // Past MAX_DEPTH with 4-way branching still rejects immediately.
        let mut too_deep = BTreeMap::new();
        for i in 0..17 {
            let next = format!("N{}", i + 1);
            too_deep.insert(
                format!("N{i}"),
                parse_wpilib_schema(&format!("{next} a;{next} b;{next} c;{next} d")).unwrap(),
            );
        }
        too_deep.insert("N17".into(), parse_wpilib_schema("uint8 x").unwrap());
        let mut visited = Vec::new();
        let mut memo = HashMap::new();
        assert_eq!(
            struct_byte_size("N0", &too_deep, &mut visited, &mut memo, 0),
            None
        );

        // A cached struct valid at a shallow depth is rejected when reached past MAX_DEPTH.
        let mut mixed = BTreeMap::new();
        mixed.insert("Root".into(), parse_wpilib_schema("Sub s;M1 m").unwrap());
        for i in 1..10 {
            mixed.insert(
                format!("M{i}"),
                parse_wpilib_schema(&format!("M{} next", i + 1)).unwrap(),
            );
        }
        mixed.insert("M10".into(), parse_wpilib_schema("Sub leaf").unwrap());
        for i in 0..7 {
            let cur = if i == 0 {
                "Sub".into()
            } else {
                format!("S{i}")
            };
            mixed.insert(
                cur,
                parse_wpilib_schema(&format!("S{} next", i + 1)).unwrap(),
            );
        }
        mixed.insert("S7".into(), parse_wpilib_schema("uint8 x").unwrap());
        let mut visited = Vec::new();
        let mut memo = HashMap::new();
        assert_eq!(
            struct_byte_size("Root", &mixed, &mut visited, &mut memo, 0),
            None
        );
        assert_eq!(memo.get("Sub"), Some(&(1, 7)));
    }
}
