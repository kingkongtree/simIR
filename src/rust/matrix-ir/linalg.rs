// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Offline Linalg-subset canonical JSON importer for the neutral matrix IR (ADR 0066).
//!
//! This is not a raw MLIR parser and never links MLIR/LLVM/IREE. An external pinned tool
//! emits the bounded canonical JSON subset below; this module validates it fail-closed and
//! lowers it into typed [`crate::schema::MatrixIr`].
//!
//! Accepted document (`simir.linalg-subset/0.1`):
//!
//! ```json
//! {"schema":"simir.linalg-subset/0.1","ops":[
//!   {"id":0,"op":"load","rows":2,"cols":2,"dtype":"i8","layout":"row_major",
//!    "dst":"tile_reg[0]","src":"mem[dtcm:0]"},
//!   {"id":1,"op":"matmul","m":2,"n":2,"k":2,"dtype":"i8","acc":"i32",
//!    "rounding":"exact","transpose_a":false,"transpose_b":false,
//!    "dst":"tile_reg[2]","lhs":"tile_reg[0]","rhs":"tile_reg[1]"},
//!   {"id":2,"op":"transpose","rows":2,"cols":2,"dtype":"i8",
//!    "layout":"row_major","src":"tile_reg[2]","dst":"tile_reg[3]"},
//!   {"id":3,"op":"store","rows":2,"cols":2,"dtype":"i8",
//!    "layout":"row_major","src":"tile_reg[3]","dst":"mem[shared:64]"},
//!   {"id":4,"op":"fence","targets":[1,2],"scope":"device"}
//! ]}
//! ```
//!
//! Excluded by v0.1 and rejected fail-closed: `linalg.generic` capability-gated payloads,
//! dynamic shapes, control flow, unlisted ops/fields/dtypes/roundings, floats, raw MLIR
//! text, duplicate keys, and non-canonical resource strings.

use std::collections::BTreeMap;

use dialect::{Verify, VerifyError, VerifyErrorKind};

use crate::schema::{
    AccDType, DType, FenceScope, Layout, MatrixIr, MatrixOp, MatrixOpKind, MemSpace, MmaShape,
    Resource, Rounding, Shape,
};

/// Canonical JSON schema identifier accepted by the importer.
pub const LINALG_SUBSET_SCHEMA: &str = "simir.linalg-subset/0.1";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Json {
    Bool(bool),
    Int(u64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn parse(mut self) -> Result<Json, VerifyError> {
        self.skip_ws();
        let value = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(parse_error("json", "trailing characters after document"));
        }
        Ok(value)
    }

    fn skip_ws(&mut self) {
        while let Some(&byte) = self.bytes.get(self.pos) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, byte: u8, path: &str) -> Result<(), VerifyError> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(parse_error(path, format!("expected '{}'", byte as char)))
        }
    }

    fn parse_value(&mut self) -> Result<Json, VerifyError> {
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => Ok(Json::Str(self.parse_string()?)),
            Some(b't') => {
                self.literal(b"true")?;
                Ok(Json::Bool(true))
            }
            Some(b'f') => {
                self.literal(b"false")?;
                Ok(Json::Bool(false))
            }
            Some(b'-') => Err(parse_error(
                "json",
                "negative numbers are not supported by the v0.1 subset",
            )),
            Some(byte) if byte.is_ascii_digit() => Ok(Json::Int(self.parse_int()?)),
            Some(byte) => Err(parse_error(
                "json",
                format!("unexpected byte '{}'", byte as char),
            )),
            None => Err(parse_error("json", "unexpected end of input")),
        }
    }

    fn literal(&mut self, expected: &[u8]) -> Result<(), VerifyError> {
        if self.bytes.get(self.pos..self.pos + expected.len()) == Some(expected) {
            self.pos += expected.len();
            Ok(())
        } else {
            Err(parse_error("json", "invalid literal"))
        }
    }

    fn parse_string(&mut self) -> Result<String, VerifyError> {
        self.expect(b'"', "json")?;
        let start = self.pos;
        while let Some(byte) = self.peek() {
            match byte {
                b'"' => {
                    let slice = &self.bytes[start..self.pos];
                    self.pos += 1;
                    return std::str::from_utf8(slice)
                        .map(str::to_owned)
                        .map_err(|_| parse_error("json", "invalid UTF-8 in string"));
                }
                b'\\' => {
                    return Err(parse_error(
                        "json",
                        "string escapes are not supported by the v0.1 subset",
                    ));
                }
                0x00..=0x1f => {
                    return Err(parse_error("json", "control character in string"));
                }
                _ => self.pos += 1,
            }
        }
        Err(parse_error("json", "unterminated string"))
    }

    fn parse_int(&mut self) -> Result<u64, VerifyError> {
        let start = self.pos;
        while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| parse_error("json", "invalid integer"))?;
        if text.len() > 1 && text.starts_with('0') {
            return Err(parse_error("json", "leading zeros are not allowed"));
        }
        match self.peek() {
            Some(b'.' | b'e' | b'E') => Err(parse_error(
                "json",
                "floating point values are not supported by the v0.1 subset",
            )),
            _ => text
                .parse::<u64>()
                .map_err(|_| parse_error("json", "integer out of range")),
        }
    }

    fn parse_value_after_sep(&mut self) -> Result<Json, VerifyError> {
        self.skip_ws();
        self.parse_value()
    }

    fn parse_array(&mut self) -> Result<Json, VerifyError> {
        self.expect(b'[', "json")?;
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(parse_error("json", "expected ',' or ']'")),
            }
        }
    }

    fn parse_object(&mut self) -> Result<Json, VerifyError> {
        self.expect(b'{', "json")?;
        self.skip_ws();
        let mut object = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(object));
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(parse_error("json", "expected object key string"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':', "json")?;
            let value = self.parse_value_after_sep()?;
            if object.insert(key.clone(), value).is_some() {
                return Err(VerifyError::new(
                    VerifyErrorKind::Duplicate,
                    format!("json.{key}"),
                    "duplicate object key",
                ));
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(object));
                }
                _ => return Err(parse_error("json", "expected ',' or '}'")),
            }
        }
    }
}

fn parse_error(path: &str, detail: impl Into<String>) -> VerifyError {
    VerifyError::new(VerifyErrorKind::InvalidValue, path, detail)
}

fn as_object<'a>(value: &'a Json, path: &str) -> Result<&'a BTreeMap<String, Json>, VerifyError> {
    match value {
        Json::Obj(object) => Ok(object),
        _ => Err(VerifyError::invalid(path, "expected a JSON object")),
    }
}

fn field<'a>(
    object: &'a BTreeMap<String, Json>,
    key: &str,
    path: &str,
) -> Result<&'a Json, VerifyError> {
    object.get(key).ok_or_else(|| {
        VerifyError::new(
            VerifyErrorKind::MissingField,
            format!("{path}.{key}"),
            "missing required field",
        )
    })
}

fn check_keys(
    object: &BTreeMap<String, Json>,
    allowed: &[&str],
    path: &str,
) -> Result<(), VerifyError> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(VerifyError::new(
                VerifyErrorKind::Unsupported,
                format!("{path}.{key}"),
                "unknown field in v0.1 Linalg subset",
            ));
        }
    }
    Ok(())
}

fn as_bool(value: &Json, path: &str) -> Result<bool, VerifyError> {
    match value {
        Json::Bool(flag) => Ok(*flag),
        _ => Err(VerifyError::invalid(path, "expected a boolean")),
    }
}

fn as_u32(value: &Json, path: &str) -> Result<u32, VerifyError> {
    match value {
        Json::Int(number) => u32::try_from(*number)
            .map_err(|_| VerifyError::out_of_range(path, "integer exceeds u32 range")),
        _ => Err(VerifyError::invalid(
            path,
            "expected a non-negative integer",
        )),
    }
}

fn as_str<'a>(value: &'a Json, path: &str) -> Result<&'a str, VerifyError> {
    match value {
        Json::Str(text) => Ok(text),
        _ => Err(VerifyError::invalid(path, "expected a string")),
    }
}

fn parse_dtype(value: &str, path: &str) -> Result<DType, VerifyError> {
    match value {
        "i8" => Ok(DType::I8),
        "bf16" => Ok(DType::Bf16),
        "fp32" => Ok(DType::Fp32),
        other => Err(VerifyError::new(
            VerifyErrorKind::Unsupported,
            path,
            format!("unsupported v0.1 dtype {other:?}"),
        )),
    }
}

fn parse_acc(value: &str, path: &str) -> Result<AccDType, VerifyError> {
    match value {
        "i32" => Ok(AccDType::I32),
        "fp32" => Ok(AccDType::Fp32),
        other => Err(VerifyError::new(
            VerifyErrorKind::Unsupported,
            path,
            format!("unsupported v0.1 accumulator dtype {other:?}"),
        )),
    }
}

fn parse_rounding(value: &str, path: &str) -> Result<Rounding, VerifyError> {
    match value {
        "exact" => Ok(Rounding::Exact),
        "rne" => Ok(Rounding::Rne),
        "rtz" => Ok(Rounding::Rtz),
        "rdn" => Ok(Rounding::Rdn),
        "rup" => Ok(Rounding::Rup),
        other => Err(VerifyError::new(
            VerifyErrorKind::Unsupported,
            path,
            format!("unsupported rounding {other:?}"),
        )),
    }
}

fn parse_layout(value: &str, path: &str) -> Result<Layout, VerifyError> {
    match value {
        "row_major" => Ok(Layout::RowMajor),
        "col_major" => Ok(Layout::ColMajor),
        other => Err(VerifyError::new(
            VerifyErrorKind::Unsupported,
            path,
            format!("unsupported layout {other:?}"),
        )),
    }
}

fn parse_space(value: &str, path: &str) -> Result<MemSpace, VerifyError> {
    match value {
        "shared" => Ok(MemSpace::Shared),
        "itcm" => Ok(MemSpace::Itcm),
        "dtcm" => Ok(MemSpace::Dtcm),
        other => Err(VerifyError::new(
            VerifyErrorKind::Unsupported,
            path,
            format!("unsupported memory space {other:?}"),
        )),
    }
}

fn parse_scope(value: &str, path: &str) -> Result<FenceScope, VerifyError> {
    match value {
        "device" => Ok(FenceScope::Device),
        "matrix" => Ok(FenceScope::Matrix),
        "system" => Ok(FenceScope::System),
        other => Err(VerifyError::new(
            VerifyErrorKind::Unsupported,
            path,
            format!("unsupported fence scope {other:?}"),
        )),
    }
}

fn parse_digits(value: &str, path: &str) -> Result<u64, VerifyError> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(VerifyError::invalid(path, "expected decimal digits"));
    }
    value
        .parse::<u64>()
        .map_err(|_| VerifyError::out_of_range(path, "integer out of range"))
}

fn parse_resource(value: &str, path: &str) -> Result<Resource, VerifyError> {
    if let Some(inner) = value
        .strip_prefix("tile_reg[")
        .and_then(|v| v.strip_suffix(']'))
    {
        let index = parse_digits(inner, path)?;
        return u8::try_from(index)
            .map(Resource::TileReg)
            .map_err(|_| VerifyError::out_of_range(path, "tile register index out of range"));
    }
    if let Some(inner) = value
        .strip_prefix("acc_reg[")
        .and_then(|v| v.strip_suffix(']'))
    {
        let index = parse_digits(inner, path)?;
        return u8::try_from(index).map(Resource::AccReg).map_err(|_| {
            VerifyError::out_of_range(path, "accumulator register index out of range")
        });
    }
    if let Some(inner) = value.strip_prefix("mem[").and_then(|v| v.strip_suffix(']')) {
        let (space, offset) = inner
            .split_once(':')
            .ok_or_else(|| VerifyError::invalid(path, "expected mem[space:offset]"))?;
        let space = parse_space(space, path)?;
        let offset = u32::try_from(parse_digits(offset, path)?)
            .map_err(|_| VerifyError::out_of_range(path, "memory offset exceeds u32 range"))?;
        return Ok(Resource::Mem { space, offset });
    }
    Err(VerifyError::invalid(
        path,
        "expected tile_reg[N], acc_reg[N], or mem[space:offset]",
    ))
}

fn parse_op(value: &Json, index: usize) -> Result<MatrixOp, VerifyError> {
    let path = format!("ops[{index}]");
    let object = as_object(value, &path)?;
    let op_name = as_str(field(object, "op", &path)?, &format!("{path}.op"))?;
    let id = as_u32(field(object, "id", &path)?, &format!("{path}.id"))?;
    let kind = match op_name {
        "load" => {
            check_keys(
                object,
                &["id", "op", "rows", "cols", "dtype", "layout", "dst", "src"],
                &path,
            )?;
            let shape = Shape::new(
                as_u32(field(object, "rows", &path)?, &format!("{path}.rows"))?,
                as_u32(field(object, "cols", &path)?, &format!("{path}.cols"))?,
            );
            let dtype = parse_dtype(
                as_str(field(object, "dtype", &path)?, &format!("{path}.dtype"))?,
                &format!("{path}.dtype"),
            )?;
            let layout = parse_layout(
                as_str(field(object, "layout", &path)?, &format!("{path}.layout"))?,
                &format!("{path}.layout"),
            )?;
            let dst = parse_resource(
                as_str(field(object, "dst", &path)?, &format!("{path}.dst"))?,
                &format!("{path}.dst"),
            )?;
            let src = parse_resource(
                as_str(field(object, "src", &path)?, &format!("{path}.src"))?,
                &format!("{path}.src"),
            )?;
            MatrixOpKind::Load {
                dst,
                src,
                shape,
                dtype,
                layout,
            }
        }
        "store" => {
            check_keys(
                object,
                &["id", "op", "rows", "cols", "dtype", "layout", "src", "dst"],
                &path,
            )?;
            let shape = Shape::new(
                as_u32(field(object, "rows", &path)?, &format!("{path}.rows"))?,
                as_u32(field(object, "cols", &path)?, &format!("{path}.cols"))?,
            );
            let dtype = parse_dtype(
                as_str(field(object, "dtype", &path)?, &format!("{path}.dtype"))?,
                &format!("{path}.dtype"),
            )?;
            let layout = parse_layout(
                as_str(field(object, "layout", &path)?, &format!("{path}.layout"))?,
                &format!("{path}.layout"),
            )?;
            let src = parse_resource(
                as_str(field(object, "src", &path)?, &format!("{path}.src"))?,
                &format!("{path}.src"),
            )?;
            let dst = parse_resource(
                as_str(field(object, "dst", &path)?, &format!("{path}.dst"))?,
                &format!("{path}.dst"),
            )?;
            MatrixOpKind::Store {
                src,
                dst,
                shape,
                dtype,
                layout,
            }
        }
        "matmul" => {
            check_keys(
                object,
                &[
                    "id",
                    "op",
                    "m",
                    "n",
                    "k",
                    "dtype",
                    "acc",
                    "rounding",
                    "transpose_a",
                    "transpose_b",
                    "accumulate",
                    "dst",
                    "lhs",
                    "rhs",
                ],
                &path,
            )?;
            let shape = MmaShape::new(
                as_u32(field(object, "m", &path)?, &format!("{path}.m"))?,
                as_u32(field(object, "n", &path)?, &format!("{path}.n"))?,
                as_u32(field(object, "k", &path)?, &format!("{path}.k"))?,
            );
            let dtype = parse_dtype(
                as_str(field(object, "dtype", &path)?, &format!("{path}.dtype"))?,
                &format!("{path}.dtype"),
            )?;
            let acc = parse_acc(
                as_str(field(object, "acc", &path)?, &format!("{path}.acc"))?,
                &format!("{path}.acc"),
            )?;
            let rounding = parse_rounding(
                as_str(
                    field(object, "rounding", &path)?,
                    &format!("{path}.rounding"),
                )?,
                &format!("{path}.rounding"),
            )?;
            let transpose_a = as_bool(
                field(object, "transpose_a", &path)?,
                &format!("{path}.transpose_a"),
            )?;
            let transpose_b = as_bool(
                field(object, "transpose_b", &path)?,
                &format!("{path}.transpose_b"),
            )?;
            let accumulate = match object.get("accumulate") {
                Some(value) => as_bool(value, &format!("{path}.accumulate"))?,
                None => false,
            };
            let dst = parse_resource(
                as_str(field(object, "dst", &path)?, &format!("{path}.dst"))?,
                &format!("{path}.dst"),
            )?;
            let lhs = parse_resource(
                as_str(field(object, "lhs", &path)?, &format!("{path}.lhs"))?,
                &format!("{path}.lhs"),
            )?;
            let rhs = parse_resource(
                as_str(field(object, "rhs", &path)?, &format!("{path}.rhs"))?,
                &format!("{path}.rhs"),
            )?;
            MatrixOpKind::Mma {
                dst,
                lhs,
                rhs,
                shape,
                dtype,
                acc,
                rounding,
                transpose_a,
                transpose_b,
                accumulate,
            }
        }
        "transpose" => {
            check_keys(
                object,
                &["id", "op", "rows", "cols", "dtype", "layout", "src", "dst"],
                &path,
            )?;
            let rows = as_u32(field(object, "rows", &path)?, &format!("{path}.rows"))?;
            let cols = as_u32(field(object, "cols", &path)?, &format!("{path}.cols"))?;
            let dtype = parse_dtype(
                as_str(field(object, "dtype", &path)?, &format!("{path}.dtype"))?,
                &format!("{path}.dtype"),
            )?;
            let layout = parse_layout(
                as_str(field(object, "layout", &path)?, &format!("{path}.layout"))?,
                &format!("{path}.layout"),
            )?;
            let src = parse_resource(
                as_str(field(object, "src", &path)?, &format!("{path}.src"))?,
                &format!("{path}.src"),
            )?;
            let dst = parse_resource(
                as_str(field(object, "dst", &path)?, &format!("{path}.dst"))?,
                &format!("{path}.dst"),
            )?;
            MatrixOpKind::Transpose {
                dst,
                src,
                rows,
                cols,
                dtype,
                layout,
            }
        }
        "fence" => {
            check_keys(object, &["id", "op", "targets", "scope"], &path)?;
            let raw_targets = match field(object, "targets", &path)? {
                Json::Arr(items) => items,
                _ => {
                    return Err(VerifyError::invalid(
                        format!("{path}.targets"),
                        "expected an array of op ids",
                    ));
                }
            };
            let mut targets = Vec::with_capacity(raw_targets.len());
            for (target_index, item) in raw_targets.iter().enumerate() {
                targets.push(as_u32(item, &format!("{path}.targets[{target_index}]"))?);
            }
            let scope = parse_scope(
                as_str(field(object, "scope", &path)?, &format!("{path}.scope"))?,
                &format!("{path}.scope"),
            )?;
            MatrixOpKind::Fence { targets, scope }
        }
        "generic" => {
            return Err(VerifyError::new(
                VerifyErrorKind::Unsupported,
                format!("{path}.op"),
                "linalg.generic payload classes are capability-gated and not accepted in v0.1",
            ));
        }
        other => {
            return Err(VerifyError::new(
                VerifyErrorKind::Unsupported,
                format!("{path}.op"),
                format!("unsupported Linalg op {other:?}"),
            ));
        }
    };
    Ok(MatrixOp::new(id, kind))
}

/// Import one canonical JSON Linalg-subset document into a verified neutral matrix IR.
pub fn import_linalg_subset(text: &str) -> Result<MatrixIr, VerifyError> {
    let document = Parser::new(text).parse()?;
    let root = as_object(&document, "document")?;
    check_keys(root, &["schema", "ops"], "document")?;
    let schema = as_str(field(root, "schema", "document")?, "document.schema")?;
    if schema != LINALG_SUBSET_SCHEMA {
        return Err(VerifyError::new(
            VerifyErrorKind::UnsupportedVersion,
            "document.schema",
            format!("expected {LINALG_SUBSET_SCHEMA}, got {schema:?}"),
        ));
    }
    let raw_ops = match field(root, "ops", "document")? {
        Json::Arr(items) => items,
        _ => return Err(VerifyError::invalid("document.ops", "expected an array")),
    };
    let mut ops = Vec::with_capacity(raw_ops.len());
    for (index, item) in raw_ops.iter().enumerate() {
        ops.push(parse_op(item, index)?);
    }
    let ir = MatrixIr::from_ops(ops);
    ir.verify()?;
    Ok(ir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dialect::Render;

    const VALID: &str = r#"{
      "schema": "simir.linalg-subset/0.1",
      "ops": [
        {"id": 0, "op": "load", "rows": 2, "cols": 2, "dtype": "i8", "layout": "row_major",
         "dst": "tile_reg[0]", "src": "mem[dtcm:0]"},
        {"id": 1, "op": "load", "rows": 2, "cols": 2, "dtype": "i8", "layout": "row_major",
         "dst": "tile_reg[1]", "src": "mem[dtcm:4]"},
        {"id": 2, "op": "matmul", "m": 2, "n": 2, "k": 2, "dtype": "i8", "acc": "i32",
         "rounding": "exact", "transpose_a": false, "transpose_b": false,
         "dst": "tile_reg[2]", "lhs": "tile_reg[0]", "rhs": "tile_reg[1]"},
        {"id": 3, "op": "transpose", "rows": 2, "cols": 2, "dtype": "i8",
         "layout": "row_major", "src": "tile_reg[2]", "dst": "tile_reg[3]"},
        {"id": 4, "op": "store", "rows": 2, "cols": 2, "dtype": "i8",
         "layout": "row_major", "src": "tile_reg[3]", "dst": "mem[shared:64]"},
        {"id": 5, "op": "fence", "targets": [2, 3, 4], "scope": "device"}
      ]
    }"#;

    #[test]
    fn accepts_valid_subset_as_golden_sequence() {
        let imported = import_linalg_subset(VALID).unwrap();
        assert_eq!(imported, crate::schema::golden_i8_gemm());
        assert!(imported.render().contains("mma tile_reg[2]"));
    }

    #[test]
    fn rejects_wrong_schema_and_unknown_document_fields() {
        assert!(import_linalg_subset(r#"{"schema":"simir.linalg-subset/9.9","ops":[]}"#).is_err());
        assert!(
            import_linalg_subset(r#"{"schema":"simir.linalg-subset/0.1","ops":[],"x":1}"#).is_err()
        );
        assert!(import_linalg_subset("func @f(%arg0: tensor<2x2xi8>) {").is_err());
    }

    #[test]
    fn rejects_generic_and_unknown_ops() {
        let generic = r#"{"schema":"simir.linalg-subset/0.1","ops":[
          {"id":0,"op":"generic","payload":"relu"}]}"#;
        assert!(matches!(
            import_linalg_subset(generic),
            Err(VerifyError {
                kind: VerifyErrorKind::Unsupported,
                ..
            })
        ));
        let unknown = r#"{"schema":"simir.linalg-subset/0.1","ops":[
          {"id":0,"op":"conv2d"}]}"#;
        assert!(import_linalg_subset(unknown).is_err());
    }

    #[test]
    fn rejects_excluded_dynamic_and_noncanonical_inputs() {
        let dynamic = VALID.replace("\"rows\": 2", "\"rows\": \"?\"");
        assert!(import_linalg_subset(&dynamic).is_err());
        let float = VALID.replace("\"m\": 2", "\"m\": 2.5");
        assert!(import_linalg_subset(&float).is_err());
        let unknown_field = VALID.replace("\"acc\": \"i32\"", "\"acc\": \"i32\", \"ssa\": 1");
        assert!(import_linalg_subset(&unknown_field).is_err());
        let bad_resource = VALID.replace("mem[dtcm:0]", "mem[dtcm]");
        assert!(import_linalg_subset(&bad_resource).is_err());
        let missing = VALID.replace("\"n\": 2, ", "");
        assert!(matches!(
            import_linalg_subset(&missing),
            Err(VerifyError {
                kind: VerifyErrorKind::MissingField,
                ..
            })
        ));
        let duplicate_key = VALID.replace("\"id\": 0,", "\"id\": 0, \"id\": 0,");
        assert!(matches!(
            import_linalg_subset(&duplicate_key),
            Err(VerifyError {
                kind: VerifyErrorKind::Duplicate,
                ..
            })
        ));
    }

    #[test]
    fn rejects_invalid_types_rounding_and_ids() {
        let bad_dtype = VALID.replace("\"dtype\": \"i8\"", "\"dtype\": \"fp16\"");
        assert!(import_linalg_subset(&bad_dtype).is_err());
        let bad_rounding = VALID.replace("\"rounding\": \"exact\"", "\"rounding\": \"rne\"");
        assert!(import_linalg_subset(&bad_rounding).is_err());
        let bad_scope = VALID.replace("\"scope\": \"device\"", "\"scope\": \"global\"");
        assert!(import_linalg_subset(&bad_scope).is_err());
        let bad_id = VALID.replace("\"id\": 1,", "\"id\": 7,");
        assert!(import_linalg_subset(&bad_id).is_err());
        assert!(import_linalg_subset(&VALID.replace("}", "")).is_err());
    }
}
