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

use std::collections::{BTreeMap, BTreeSet, HashMap};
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
    let mut p = IdlParser { src, i: 0 };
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
    src: &'a str,
    i: usize,
}

impl<'a> IdlParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.i += 1;
        }
    }

    fn is_ident_start(c: char) -> bool {
        c.is_alphabetic() || c == '_'
    }

    fn take_ident(&mut self) -> Option<String> {
        let start = self.i;
        let mut chars = self.src.get(start..)?.chars();
        let first = chars.next()?;
        if !Self::is_ident_start(first) {
            return None;
        }
        self.i += first.len_utf8();
        for c in chars {
            if c.is_alphanumeric() || c == '_' {
                self.i += c.len_utf8();
            } else {
                break;
            }
        }
        Some(self.src[start..self.i].to_string())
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
        self.src[start..self.i].parse::<usize>().ok()
    }

    fn parse_i64(&mut self) -> Option<i64> {
        let start = self.i;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.i += 1;
        }
        let num_start = self.i;
        let bytes = self.src.as_bytes();
        if bytes.get(self.i..self.i + 2) == Some(b"0x")
            || bytes.get(self.i..self.i + 2) == Some(b"0X")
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
            let neg = bytes[start] == b'-';
            let hex = &self.src[hex_start..self.i];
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
            self.src[start..self.i].parse::<i64>().ok()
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

const BUILTIN_WPILIB_SCHEMAS: &[(&str, &str)] = &[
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
    ("ControlWord", "uint64 opModeHash:56;enum{unknown=0,autonomous=1,teleoperated=2,utility=3} uint64 robotMode:2;bool enabled:1;bool eStop:1;bool fmsAttached:1;bool dsAttached:1;"),
    ("ChassisVelocities", "double vx;double vy;double omega"),
    ("ChassisAccelerations", "double ax;double ay;double alpha"),
    ("SwerveModuleVelocity", "double velocity;Rotation2d angle"),
    ("SwerveModuleAcceleration", "double acceleration;Rotation2d angle"),
    ("DifferentialDriveWheelVelocities", "double left;double right"),
    ("DifferentialDriveWheelAccelerations", "double left;double right"),
    ("MecanumDriveWheelVelocities", "double front_left;double front_right;double rear_left;double rear_right"),
    ("MecanumDriveWheelAccelerations", "double front_left;double front_right;double rear_left;double rear_right"),
    ("HolonomicSample", "double time;Pose2d pose;ChassisVelocities velocity;ChassisAccelerations acceleration"),
    ("DifferentialSample", "double time;Pose2d pose;ChassisVelocities velocity;ChassisAccelerations acceleration;double leftVelocity;double rightVelocity"),
];

/// Pre-seeded canonical WPILib struct schemas used before or without
/// server-advertised `/.schema/struct:<Name>` topics.
pub fn builtin_wpilib_schemas() -> BTreeMap<String, Vec<WpilibField>> {
    let mut map = BTreeMap::new();
    for &(name, src) in BUILTIN_WPILIB_SCHEMAS {
        if let Some(fields) = parse_wpilib_schema(src) {
            map.insert(name.to_string(), fields);
        }
    }
    map
}

/// Names of the pre-seeded canonical WPILib struct schemas returned by
/// [`builtin_wpilib_schemas`].
pub fn builtin_wpilib_schema_names() -> BTreeSet<&'static str> {
    BUILTIN_WPILIB_SCHEMAS
        .iter()
        .map(|&(name, _)| name)
        .collect()
}

/// Compute the packed byte size of a named WPILib struct schema, enforcing
/// empty-schema, cycle, depth, and overflow guards.
pub fn schema_byte_size(name: &str, schemas: &BTreeMap<String, Vec<WpilibField>>) -> Option<usize> {
    let mut visited = Vec::new();
    let mut memo = HashMap::new();
    let (size, _) = struct_byte_size(name, schemas, &mut visited, &mut memo, 0)?;
    (size > 0).then_some(size)
}

/// Typed representation of a dynamically decoded WPILib struct value.
#[derive(Debug, Clone, PartialEq)]
pub enum DecodedValue {
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    Str(String),
    Enum {
        raw: i64,
        variant: Option<String>,
    },
    Array {
        items: Vec<DecodedValue>,
        total_len: usize,
        truncated: bool,
    },
    Struct(Vec<(String, DecodedValue)>),
}

/// Result of decoding a WPILib binary struct payload with
/// [`decode_dynamic_struct_typed`].
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedStruct {
    pub struct_name: String,
    pub is_array: bool,
    pub value: DecodedValue,
    pub byte_len: usize,
}

/// Decode a WPILib binary struct payload (`struct:<Name>` or `struct:<Name>[]`)
/// into typed [`DecodedValue`] trees using `schemas`.
///
/// `max_array_elems == 0` disables array truncation; otherwise both top-level
/// struct arrays and nested fixed-length arrays are capped to `max_array_elems`
/// items while recording `total_len` and `truncated`. Empty (0-byte)
/// `struct:<Name>[]` payloads decode to an empty `DecodedValue::Array` when
/// `<Name>` exists in `schemas` with a positive byte size. Full IEEE-754 `f64`
/// values (including `NaN`/`Infinity`/`-Infinity`) and unquoted UTF-8 strings
/// are preserved.
pub fn decode_dynamic_struct_typed(
    type_str: &str,
    bytes: &[u8],
    schemas: &BTreeMap<String, Vec<WpilibField>>,
    max_array_elems: usize,
) -> Option<DecodedStruct> {
    let rest = type_str.strip_prefix("struct:")?;
    let mut memo = HashMap::new();
    let mut visited = Vec::new();
    if let Some(elem_name) = rest.strip_suffix("[]") {
        let (elem_size, _) = struct_byte_size(elem_name, schemas, &mut visited, &mut memo, 0)?;
        if elem_size == 0 || !bytes.len().is_multiple_of(elem_size) {
            return None;
        }
        let total_len = bytes.len() / elem_size;
        let limit = array_limit(total_len, max_array_elems);
        let mut ctx = TypedDecodeCtx {
            schemas,
            visited: Vec::new(),
            memo: &mut memo,
            max_array_elems,
        };
        let mut items = Vec::with_capacity(limit);
        for idx in 0..limit {
            let chunk = &bytes[idx * elem_size..(idx + 1) * elem_size];
            items.push(decode_struct_typed(elem_name, chunk, 0, &mut ctx)?);
        }
        Some(DecodedStruct {
            struct_name: elem_name.to_string(),
            is_array: true,
            value: DecodedValue::Array {
                items,
                total_len,
                truncated: limit < total_len,
            },
            byte_len: bytes.len(),
        })
    } else {
        let (expected, _) = struct_byte_size(rest, schemas, &mut visited, &mut memo, 0)?;
        if expected == 0 || bytes.len() != expected {
            return None;
        }
        let mut ctx = TypedDecodeCtx {
            schemas,
            visited: Vec::new(),
            memo: &mut memo,
            max_array_elems,
        };
        let value = decode_struct_typed(rest, bytes, 0, &mut ctx)?;
        Some(DecodedStruct {
            struct_name: rest.to_string(),
            is_array: false,
            value,
            byte_len: bytes.len(),
        })
    }
}

struct TypedDecodeCtx<'a, 'm> {
    schemas: &'a BTreeMap<String, Vec<WpilibField>>,
    visited: Vec<&'a str>,
    memo: &'m mut HashMap<&'a str, (usize, usize)>,
    max_array_elems: usize,
}

fn array_limit(total: usize, max_array_elems: usize) -> usize {
    if max_array_elems == 0 {
        total
    } else {
        total.min(max_array_elems)
    }
}

fn decode_struct_typed<'a>(
    name: &'a str,
    bytes: &[u8],
    depth: usize,
    ctx: &mut TypedDecodeCtx<'a, '_>,
) -> Option<DecodedValue> {
    if depth > MAX_DEPTH || ctx.visited.contains(&name) {
        return None;
    }
    let fields = ctx.schemas.get(name)?;
    ctx.visited.push(name);
    let mut offset = 0usize;
    let mut active_bf: Option<(usize, usize, u8)> = None;
    let mut out = Vec::with_capacity(fields.len());

    for field in fields {
        if let Some(bw) = field.bit_width {
            let raw = extract_bitfield(bytes, offset, &mut active_bf, &field.ty, bw)?;
            let value = if field.ty == WpilibType::Bool {
                DecodedValue::Bool(raw != 0)
            } else if field.ty.is_signed_int() {
                int_to_decoded(sign_extend_bitfield(raw, bw), &field.enum_values)
            } else {
                uint_to_decoded(raw, &field.enum_values)
            };
            out.push((field.name.clone(), value));
            continue;
        }

        if let Some((wo, prev_storage, _)) = active_bf.take() {
            offset = wo.checked_add(prev_storage)?;
        }

        if field.ty == WpilibType::Char {
            if let Some(len) = field.array_len {
                let slice = bytes.get(offset..offset.checked_add(len)?)?;
                let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                let text = String::from_utf8_lossy(&slice[..end]).into_owned();
                out.push((field.name.clone(), DecodedValue::Str(text)));
                offset += len;
                continue;
            }
        }

        let value = match &field.ty {
            WpilibType::Struct(sub) => {
                let (elem_size, _) = struct_byte_size(
                    sub.as_str(),
                    ctx.schemas,
                    &mut ctx.visited,
                    ctx.memo,
                    depth + 1,
                )?;
                if let Some(len) = field.array_len {
                    let limit = array_limit(len, ctx.max_array_elems);
                    let mut items = Vec::with_capacity(limit);
                    for idx in 0..limit {
                        let start = offset.checked_add(idx.checked_mul(elem_size)?)?;
                        let chunk = bytes.get(start..start.checked_add(elem_size)?)?;
                        items.push(decode_struct_typed(sub.as_str(), chunk, depth + 1, ctx)?);
                    }
                    offset = offset.checked_add(elem_size.checked_mul(len)?)?;
                    DecodedValue::Array {
                        items,
                        total_len: len,
                        truncated: limit < len,
                    }
                } else {
                    let chunk = bytes.get(offset..offset.checked_add(elem_size)?)?;
                    let nested = decode_struct_typed(sub.as_str(), chunk, depth + 1, ctx)?;
                    offset += elem_size;
                    nested
                }
            }
            prim => {
                let unit = prim.byte_size_primitive()?;
                if let Some(len) = field.array_len {
                    let limit = array_limit(len, ctx.max_array_elems);
                    let mut items = Vec::with_capacity(limit);
                    for idx in 0..limit {
                        let start = offset.checked_add(idx.checked_mul(unit)?)?;
                        let slice = bytes.get(start..start.checked_add(unit)?)?;
                        items.push(decode_primitive_typed(prim, slice, &field.enum_values)?);
                    }
                    offset = offset.checked_add(unit.checked_mul(len)?)?;
                    DecodedValue::Array {
                        items,
                        total_len: len,
                        truncated: limit < len,
                    }
                } else {
                    let slice = bytes.get(offset..offset.checked_add(unit)?)?;
                    let prim_val = decode_primitive_typed(prim, slice, &field.enum_values)?;
                    offset += unit;
                    prim_val
                }
            }
        };
        out.push((field.name.clone(), value));
    }

    ctx.visited.pop();
    Some(DecodedValue::Struct(out))
}

fn decode_primitive_typed(
    ty: &WpilibType,
    slice: &[u8],
    enum_values: &[(i64, String)],
) -> Option<DecodedValue> {
    match ty {
        WpilibType::Bool => Some(DecodedValue::Bool(slice[0] != 0)),
        WpilibType::Char => {
            let text = if slice[0] == 0 {
                String::new()
            } else {
                String::from_utf8_lossy(slice).into_owned()
            };
            Some(DecodedValue::Str(text))
        }
        WpilibType::Int8 => Some(int_to_decoded(
            i8::from_le_bytes(slice.try_into().ok()?) as i64,
            enum_values,
        )),
        WpilibType::Int16 => Some(int_to_decoded(
            i16::from_le_bytes(slice.try_into().ok()?) as i64,
            enum_values,
        )),
        WpilibType::Int32 => Some(int_to_decoded(
            i32::from_le_bytes(slice.try_into().ok()?) as i64,
            enum_values,
        )),
        WpilibType::Int64 => Some(int_to_decoded(
            i64::from_le_bytes(slice.try_into().ok()?),
            enum_values,
        )),
        WpilibType::Uint8 => Some(uint_to_decoded(slice[0] as u64, enum_values)),
        WpilibType::Uint16 => Some(uint_to_decoded(
            u16::from_le_bytes(slice.try_into().ok()?) as u64,
            enum_values,
        )),
        WpilibType::Uint32 => Some(uint_to_decoded(
            u32::from_le_bytes(slice.try_into().ok()?) as u64,
            enum_values,
        )),
        WpilibType::Uint64 => Some(uint_to_decoded(
            u64::from_le_bytes(slice.try_into().ok()?),
            enum_values,
        )),
        WpilibType::Float32 => Some(DecodedValue::Float(
            f32::from_le_bytes(slice.try_into().ok()?) as f64,
        )),
        WpilibType::Float64 => Some(DecodedValue::Float(f64::from_le_bytes(
            slice.try_into().ok()?,
        ))),
        WpilibType::Struct(_) => None,
    }
}

fn int_to_decoded(val: i64, enum_values: &[(i64, String)]) -> DecodedValue {
    if enum_values.is_empty() {
        DecodedValue::Int(val)
    } else {
        let variant = enum_values
            .iter()
            .find(|(v, _)| *v == val)
            .map(|(_, name)| name.clone());
        DecodedValue::Enum { raw: val, variant }
    }
}

fn uint_to_decoded(val: u64, enum_values: &[(i64, String)]) -> DecodedValue {
    if enum_values.is_empty() {
        DecodedValue::Uint(val)
    } else if let Ok(raw) = i64::try_from(val) {
        let variant = enum_values
            .iter()
            .find(|(v, _)| *v == raw)
            .map(|(_, name)| name.clone());
        DecodedValue::Enum { raw, variant }
    } else {
        DecodedValue::Uint(val)
    }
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
            match active_bf {
                Some((prev_storage, used))
                    if bitfield_can_pack(prev_storage, used, &field.ty, storage, bw) =>
                {
                    active_bf = Some((prev_storage, used + bw));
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
            let raw = extract_bitfield(bytes, offset, &mut active_bf, &field.ty, bw)?;
            let formatted = if field.ty == WpilibType::Bool {
                if raw != 0 { "true" } else { "false" }.to_string()
            } else if field.ty.is_signed_int() {
                format_int_or_enum(sign_extend_bitfield(raw, bw), &field.enum_values)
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

/// Matches WPILib `StructDescriptor::CalculateOffsets`: a 1-bit `bool`
/// bitfield adopts the active unit's storage width when space remains, instead
/// of flushing the word.
fn bitfield_can_pack(
    prev_storage: usize,
    used: u8,
    ty: &WpilibType,
    storage: usize,
    bw: u8,
) -> bool {
    let eff_storage = if *ty == WpilibType::Bool && bw == 1 {
        prev_storage
    } else {
        storage
    };
    let max_bits = (eff_storage * 8) as u8;
    prev_storage == eff_storage && used.checked_add(bw).is_some_and(|s| s <= max_bits)
}

fn extract_bitfield(
    bytes: &[u8],
    offset: usize,
    active_bf: &mut Option<(usize, usize, u8)>,
    ty: &WpilibType,
    bw: u8,
) -> Option<u64> {
    let storage = ty.bitfield_storage_bytes()?;
    let max_bits = (storage * 8) as u8;
    if bw == 0 || bw > max_bits || bw > 64 {
        return None;
    }
    let (word_off, eff_storage, shift) = match *active_bf {
        Some((wo, prev_storage, used))
            if bitfield_can_pack(prev_storage, used, ty, storage, bw) =>
        {
            *active_bf = Some((wo, prev_storage, used + bw));
            (wo, prev_storage, used)
        }
        Some((wo, prev_storage, _)) => {
            let next_off = wo.checked_add(prev_storage)?;
            *active_bf = Some((next_off, storage, bw));
            (next_off, storage, 0)
        }
        None => {
            *active_bf = Some((offset, storage, bw));
            (offset, storage, 0)
        }
    };
    let slice = bytes.get(word_off..word_off.checked_add(eff_storage)?)?;
    let word = read_le_uint(slice)?;
    let mask = if bw == 64 { u64::MAX } else { (1u64 << bw) - 1 };
    Some((word >> shift) & mask)
}

fn sign_extend_bitfield(raw: u64, bw: u8) -> i64 {
    if bw == 64 {
        raw as i64
    } else {
        let shift_amt = 64 - bw;
        ((raw << shift_amt) as i64) >> shift_amt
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

    #[test]
    fn typed_decode_empty_array_and_schema_helpers() {
        let schemas = builtin_wpilib_schemas();
        let names = builtin_wpilib_schema_names();
        let expected_names: BTreeSet<&str> = schemas.keys().map(String::as_str).collect();
        assert_eq!(names, expected_names);
        assert_eq!(schema_byte_size("Pose2d", &schemas), Some(24));
        assert_eq!(schema_byte_size("SwerveModuleState", &schemas), Some(16));
        assert_eq!(schema_byte_size("Unknown", &schemas), None);

        let empty = decode_dynamic_struct_typed("struct:Pose2d[]", &[], &schemas, 4)
            .expect("empty pose array");
        assert_eq!(
            empty,
            DecodedStruct {
                struct_name: "Pose2d".into(),
                is_array: true,
                value: DecodedValue::Array {
                    items: vec![],
                    total_len: 0,
                    truncated: false,
                },
                byte_len: 0,
            }
        );
        assert!(decode_dynamic_struct_typed("struct:Unknown[]", &[], &schemas, 4).is_none());
        assert!(decode_dynamic_struct_typed("struct:Pose2d[]", &[0u8; 25], &schemas, 4).is_none());
        assert!(decode_dynamic_struct_typed("struct:Pose2d", &[], &schemas, 4).is_none());
        assert!(decode_dynamic_struct_typed("struct:Pose2d", &[0u8; 25], &schemas, 4).is_none());
        assert!(decode_dynamic_struct_typed("Pose2d", &[0u8; 24], &schemas, 4).is_none());

        let mut empty_fields = BTreeMap::new();
        empty_fields.insert("Empty".into(), Vec::new());
        assert_eq!(schema_byte_size("Empty", &empty_fields), None);
        assert!(decode_dynamic_struct_typed("struct:Empty[]", &[], &empty_fields, 0).is_none());
    }

    #[test]
    fn typed_decode_nested_struct_preserves_full_floats_and_non_finite() {
        let schemas = builtin_wpilib_schemas();
        let x = 1.23456789012345f64;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&x.to_le_bytes());
        bytes.extend_from_slice(&f64::INFINITY.to_le_bytes());
        bytes.extend_from_slice(&f64::NEG_INFINITY.to_le_bytes());

        let decoded = decode_dynamic_struct_typed("struct:Pose2d", &bytes, &schemas, 0)
            .expect("decode pose2d");
        assert_eq!(decoded.struct_name, "Pose2d");
        assert!(!decoded.is_array);
        assert_eq!(decoded.byte_len, 24);
        assert_eq!(
            decoded.value,
            DecodedValue::Struct(vec![
                (
                    "translation".into(),
                    DecodedValue::Struct(vec![
                        ("x".into(), DecodedValue::Float(x)),
                        ("y".into(), DecodedValue::Float(f64::INFINITY)),
                    ]),
                ),
                (
                    "rotation".into(),
                    DecodedValue::Struct(vec![(
                        "value".into(),
                        DecodedValue::Float(f64::NEG_INFINITY)
                    )]),
                ),
            ])
        );

        let mut nan_bytes = Vec::new();
        nan_bytes.extend_from_slice(&f64::NAN.to_le_bytes());
        nan_bytes.extend_from_slice(&0.0f64.to_le_bytes());
        nan_bytes.extend_from_slice(&0.0f64.to_le_bytes());
        let nan_decoded = decode_dynamic_struct_typed("struct:Pose2d", &nan_bytes, &schemas, 0)
            .expect("decode pose2d with nan");
        match nan_decoded.value {
            DecodedValue::Struct(fields) => match &fields[0].1 {
                DecodedValue::Struct(tr) => match tr[0].1 {
                    DecodedValue::Float(v) => assert!(v.is_nan()),
                    ref other => panic!("expected Float(NaN), got {other:?}"),
                },
                other => panic!("expected nested Struct, got {other:?}"),
            },
            other => panic!("expected Struct, got {other:?}"),
        }
    }

    #[test]
    fn typed_decode_enums_bitfields_char_array_and_primitives() {
        let mut schemas = builtin_wpilib_schemas();
        let schema = parse_wpilib_schema(
            "char name[6]; \
             char ch; \
             bool ok; \
             enum { Off=0, On=1, Err=-1 } int8 state; \
             enum { Low=0, High=2 } uint8 mode; \
             uint8 a:3; uint8 b:5; \
             int8 s:4; \
             bool flag:1; \
             float f; \
             uint64 big; \
             enum { Zero=0, One=1 } uint64 big_enum",
        )
        .unwrap();
        schemas.insert("TypedPacket".into(), schema);

        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"hi\0\0\0\0");
        bytes.push(b'Z');
        bytes.push(1);
        bytes.push((-1i8) as u8); // state = Err
        bytes.push(9u8); // mode = unknown (9)
        bytes.push((19u8 << 3) | 5u8); // a = 5, b = 19
        bytes.push(0x1Fu8); // s = -1 (bits 0..4), flag = true (bit 4; same 1-byte storage)
        bytes.extend_from_slice(&1.5f32.to_le_bytes());
        bytes.extend_from_slice(&u64::MAX.to_le_bytes());
        bytes.extend_from_slice(&(1u64 << 63).to_le_bytes());

        let decoded = decode_dynamic_struct_typed("struct:TypedPacket", &bytes, &schemas, 0)
            .expect("decode typed packet");
        assert_eq!(
            decoded.value,
            DecodedValue::Struct(vec![
                ("name".into(), DecodedValue::Str("hi".into())),
                ("ch".into(), DecodedValue::Str("Z".into())),
                ("ok".into(), DecodedValue::Bool(true)),
                (
                    "state".into(),
                    DecodedValue::Enum {
                        raw: -1,
                        variant: Some("Err".into()),
                    }
                ),
                (
                    "mode".into(),
                    DecodedValue::Enum {
                        raw: 9,
                        variant: None,
                    }
                ),
                ("a".into(), DecodedValue::Uint(5)),
                ("b".into(), DecodedValue::Uint(19)),
                ("s".into(), DecodedValue::Int(-1)),
                ("flag".into(), DecodedValue::Bool(true)),
                ("f".into(), DecodedValue::Float(1.5)),
                ("big".into(), DecodedValue::Uint(u64::MAX)),
                ("big_enum".into(), DecodedValue::Uint(1u64 << 63)),
            ])
        );
    }

    #[test]
    fn typed_decode_arrays_respect_max_elems_and_unlimited_zero() {
        let mut schemas = builtin_wpilib_schemas();
        schemas.insert(
            "Batch".into(),
            parse_wpilib_schema("int32 vals[5]; Rotation2d rots[3]").unwrap(),
        );
        let mut bytes = Vec::new();
        for v in 10..15i32 {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for r in [0.1f64, 0.2, 0.3] {
            bytes.extend_from_slice(&r.to_le_bytes());
        }

        let capped = decode_dynamic_struct_typed("struct:Batch", &bytes, &schemas, 2)
            .expect("decode capped batch");
        assert_eq!(
            capped.value,
            DecodedValue::Struct(vec![
                (
                    "vals".into(),
                    DecodedValue::Array {
                        items: vec![DecodedValue::Int(10), DecodedValue::Int(11)],
                        total_len: 5,
                        truncated: true,
                    },
                ),
                (
                    "rots".into(),
                    DecodedValue::Array {
                        items: vec![
                            DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(0.1))]),
                            DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(0.2))]),
                        ],
                        total_len: 3,
                        truncated: true,
                    },
                ),
            ])
        );

        let unlimited = decode_dynamic_struct_typed("struct:Batch", &bytes, &schemas, 0)
            .expect("decode unlimited batch");
        match unlimited.value {
            DecodedValue::Struct(fields) => {
                assert_eq!(
                    fields[0].1,
                    DecodedValue::Array {
                        items: (10..15i64).map(DecodedValue::Int).collect(),
                        total_len: 5,
                        truncated: false,
                    }
                );
                assert_eq!(
                    fields[1].1,
                    DecodedValue::Array {
                        items: vec![
                            DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(0.1))]),
                            DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(0.2))]),
                            DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(0.3))]),
                        ],
                        total_len: 3,
                        truncated: false,
                    }
                );
            }
            other => panic!("expected Struct, got {other:?}"),
        }

        // Top-level struct array truncation vs unlimited.
        let mut arr_bytes = Vec::new();
        for i in 0..4 {
            arr_bytes.extend_from_slice(&(i as f64).to_le_bytes());
        }
        let arr_capped =
            decode_dynamic_struct_typed("struct:Rotation2d[]", &arr_bytes, &schemas, 2)
                .expect("decode capped array");
        assert_eq!(arr_capped.byte_len, 32);
        assert_eq!(
            arr_capped.value,
            DecodedValue::Array {
                items: vec![
                    DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(0.0))]),
                    DecodedValue::Struct(vec![("value".into(), DecodedValue::Float(1.0))]),
                ],
                total_len: 4,
                truncated: true,
            }
        );
        let arr_all = decode_dynamic_struct_typed("struct:Rotation2d[]", &arr_bytes, &schemas, 0)
            .expect("decode unlimited array");
        assert_eq!(
            arr_all.value,
            DecodedValue::Array {
                items: (0..4)
                    .map(|i| DecodedValue::Struct(vec![(
                        "value".into(),
                        DecodedValue::Float(i as f64)
                    )]))
                    .collect(),
                total_len: 4,
                truncated: false,
            }
        );
    }

    #[test]
    fn typed_decode_rejects_cycles_and_deep_nesting() {
        let mut schemas = BTreeMap::new();
        schemas.insert("A".into(), parse_wpilib_schema("B b").unwrap());
        schemas.insert("B".into(), parse_wpilib_schema("A a").unwrap());
        assert_eq!(schema_byte_size("A", &schemas), None);
        assert!(decode_dynamic_struct_typed("struct:A", &[0u8; 8], &schemas, 0).is_none());
        assert!(decode_dynamic_struct_typed("struct:A[]", &[], &schemas, 0).is_none());

        let mut deep = BTreeMap::new();
        for i in 0..20 {
            deep.insert(
                format!("N{i}"),
                parse_wpilib_schema(&format!("N{} next", i + 1)).unwrap(),
            );
        }
        deep.insert("N20".into(), parse_wpilib_schema("uint8 x").unwrap());
        assert_eq!(schema_byte_size("N0", &deep), None);
        assert!(decode_dynamic_struct_typed("struct:N0", &[0u8; 1], &deep, 0).is_none());
    }

    #[test]
    fn control_word_packs_to_8_bytes_and_decodes_both_apis() {
        let schemas = builtin_wpilib_schemas();
        assert_eq!(schema_byte_size("ControlWord", &schemas), Some(8));

        let op_mode_hash = 0x01_23_45_67_89_AB_CDu64;
        for (mode_raw, mode_name) in [
            (0u64, "unknown"),
            (1u64, "autonomous"),
            (2u64, "teleoperated"),
            (3u64, "utility"),
        ] {
            let enabled = mode_raw % 2 == 1;
            let e_stop = mode_raw == 2;
            let fms_attached = mode_raw >= 2;
            let ds_attached = mode_raw != 0;
            let word = op_mode_hash
                | (mode_raw << 56)
                | (u64::from(enabled) << 58)
                | (u64::from(e_stop) << 59)
                | (u64::from(fms_attached) << 60)
                | (u64::from(ds_attached) << 61);
            let bytes = word.to_le_bytes();

            let typed = decode_dynamic_struct_typed("struct:ControlWord", &bytes, &schemas, 0)
                .expect("typed ControlWord decode");
            assert_eq!(typed.byte_len, 8);
            assert_eq!(
                typed.value,
                DecodedValue::Struct(vec![
                    ("opModeHash".into(), DecodedValue::Uint(op_mode_hash)),
                    (
                        "robotMode".into(),
                        DecodedValue::Enum {
                            raw: mode_raw as i64,
                            variant: Some(mode_name.into()),
                        }
                    ),
                    ("enabled".into(), DecodedValue::Bool(enabled)),
                    ("eStop".into(), DecodedValue::Bool(e_stop)),
                    ("fmsAttached".into(), DecodedValue::Bool(fms_attached)),
                    ("dsAttached".into(), DecodedValue::Bool(ds_attached)),
                ])
            );

            let flat = decode_dynamic_struct("struct:ControlWord", &bytes, &schemas)
                .expect("flat ControlWord decode");
            assert_eq!(
                flat,
                vec![
                    ("opModeHash".into(), op_mode_hash.to_string()),
                    ("robotMode".into(), mode_name.into()),
                    ("enabled".into(), enabled.to_string()),
                    ("eStop".into(), e_stop.to_string()),
                    ("fmsAttached".into(), fms_attached.to_string()),
                    ("dsAttached".into(), ds_attached.to_string()),
                ]
            );
        }

        // Verify each bool bit position independently to guard against transposition.
        for (bit, target_idx) in [(58, 2), (59, 3), (60, 4), (61, 5)] {
            let bytes = (1u64 << bit).to_le_bytes();
            let typed = decode_dynamic_struct_typed("struct:ControlWord", &bytes, &schemas, 0)
                .expect("typed single-bit ControlWord");
            match typed.value {
                DecodedValue::Struct(fields) => {
                    for (idx, (_, val)) in fields.iter().enumerate().take(6).skip(2) {
                        assert_eq!(*val, DecodedValue::Bool(idx == target_idx));
                    }
                }
                other => panic!("expected Struct, got {other:?}"),
            }
        }
    }

    #[test]
    fn bitfield_bool_packing_edge_cases() {
        let mut schemas = BTreeMap::new();
        schemas.insert(
            "BoolBeforeU64".into(),
            parse_wpilib_schema("bool a:1;uint64 b:56;").unwrap(),
        );
        schemas.insert(
            "BoolInsideU32".into(),
            parse_wpilib_schema("uint32 a:4;bool b:1;uint32 c:4;").unwrap(),
        );
        schemas.insert(
            "BoolAfterFullU64".into(),
            parse_wpilib_schema("uint64 a:64;bool b:1;").unwrap(),
        );

        assert_eq!(schema_byte_size("BoolBeforeU64", &schemas), Some(9));
        let mut b1 = vec![1u8];
        let b_val = 0xAB_CD_EF_01_23_45_67u64;
        b1.extend_from_slice(&b_val.to_le_bytes());
        assert_eq!(
            decode_dynamic_struct_typed("struct:BoolBeforeU64", &b1, &schemas, 0)
                .unwrap()
                .value,
            DecodedValue::Struct(vec![
                ("a".into(), DecodedValue::Bool(true)),
                ("b".into(), DecodedValue::Uint(b_val)),
            ])
        );

        assert_eq!(schema_byte_size("BoolInsideU32", &schemas), Some(4));
        let word32 = 10u32 | (1u32 << 4) | (13u32 << 5);
        assert_eq!(
            decode_dynamic_struct_typed("struct:BoolInsideU32", &word32.to_le_bytes(), &schemas, 0)
                .unwrap()
                .value,
            DecodedValue::Struct(vec![
                ("a".into(), DecodedValue::Uint(10)),
                ("b".into(), DecodedValue::Bool(true)),
                ("c".into(), DecodedValue::Uint(13)),
            ])
        );
        assert_eq!(
            decode_dynamic_struct("struct:BoolInsideU32", &word32.to_le_bytes(), &schemas).unwrap(),
            vec![
                ("a".into(), "10".into()),
                ("b".into(), "true".into()),
                ("c".into(), "13".into()),
            ]
        );

        assert_eq!(schema_byte_size("BoolAfterFullU64", &schemas), Some(9));
        let mut b3 = Vec::new();
        b3.extend_from_slice(&u64::MAX.to_le_bytes());
        b3.push(1u8);
        assert_eq!(
            decode_dynamic_struct_typed("struct:BoolAfterFullU64", &b3, &schemas, 0)
                .unwrap()
                .value,
            DecodedValue::Struct(vec![
                ("a".into(), DecodedValue::Uint(u64::MAX)),
                ("b".into(), DecodedValue::Bool(true)),
            ])
        );
    }

    #[test]
    fn wpilib_schema_parses_and_decodes_utf8_identifiers() {
        let fields = parse_wpilib_schema("double θ;double ω").expect("valid UTF-8 schema");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "θ");
        assert_eq!(fields[1].name, "ω");

        let mut schemas = BTreeMap::new();
        schemas.insert("AngleRate".into(), fields);
        assert_eq!(schema_byte_size("AngleRate", &schemas), Some(16));

        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1.25f64.to_le_bytes());
        bytes.extend_from_slice(&(-3.5f64).to_le_bytes());

        let typed = decode_dynamic_struct_typed("struct:AngleRate", &bytes, &schemas, 0)
            .expect("typed UTF-8 decode");
        assert_eq!(
            typed.value,
            DecodedValue::Struct(vec![
                ("θ".into(), DecodedValue::Float(1.25)),
                ("ω".into(), DecodedValue::Float(-3.5)),
            ])
        );
        let flat =
            decode_dynamic_struct("struct:AngleRate", &bytes, &schemas).expect("flat UTF-8 decode");
        assert_eq!(
            flat,
            vec![
                ("θ".into(), "1.2500".into()),
                ("ω".into(), "-3.5000".into()),
            ]
        );

        // Digit continuation works after UTF-8 start char; Unicode ws/control/format/punct rejected.
        let numbered = parse_wpilib_schema("double θ1;enum { α=0, β=1 } uint8 ψ2")
            .expect("UTF-8 ident with digits and enum");
        assert_eq!(numbered[0].name, "θ1");
        assert_eq!(numbered[1].name, "ψ2");
        assert_eq!(
            numbered[1].enum_values,
            vec![(0, "α".into()), (1, "β".into())]
        );
        assert!(parse_wpilib_schema("double \u{00A0}x").is_none());
        assert!(parse_wpilib_schema("double \u{0085}x").is_none());
        assert!(parse_wpilib_schema("double \u{200B}x").is_none());
        assert!(parse_wpilib_schema("double \u{FEFF}x").is_none());
        assert!(parse_wpilib_schema("double \u{FF1B}x").is_none());
        assert!(parse_wpilib_schema("double x\u{200B}").is_none());
        assert!(parse_wpilib_schema("double x\u{FF1B}").is_none());
    }

    #[test]
    fn all_builtin_wpilib_schemas_parse_with_positive_sizes() {
        let schemas = builtin_wpilib_schemas();
        assert_eq!(schemas.len(), BUILTIN_WPILIB_SCHEMAS.len());
        for &(name, src) in BUILTIN_WPILIB_SCHEMAS {
            assert!(
                parse_wpilib_schema(src).is_some(),
                "builtin schema {name} failed to parse: {src:?}"
            );
            assert!(
                schema_byte_size(name, &schemas).is_some(),
                "builtin schema {name} has no valid byte size"
            );
        }

        for (name, expected_size) in [
            ("ControlWord", 8),
            ("ChassisVelocities", 24),
            ("ChassisAccelerations", 24),
            ("SwerveModuleVelocity", 16),
            ("SwerveModuleAcceleration", 16),
            ("DifferentialDriveWheelVelocities", 16),
            ("DifferentialDriveWheelAccelerations", 16),
            ("MecanumDriveWheelVelocities", 32),
            ("MecanumDriveWheelAccelerations", 32),
            ("HolonomicSample", 80),
            ("DifferentialSample", 96),
        ] {
            assert_eq!(
                schema_byte_size(name, &schemas),
                Some(expected_size),
                "unexpected byte size for {name}"
            );
        }
    }
}
