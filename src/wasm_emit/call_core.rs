use super::*;

impl WasmEmitter {
    pub(crate) fn call_core(
        &mut self,
        op: &str,
        a: &[LispVal],
    ) -> Result<Vec<Instruction<'static>>, String> {
        match op {
            "try" => self.emit_try_from(a),
            "lambda" | "fn" => {
                if a.len() < 2 {
                    return Err("lambda: need params and body".into());
                }
                let LispVal::List(params) = &a[0] else {
                    return Err("lambda: params must be list".into());
                };
                let param_names: Vec<String> = params
                    .iter()
                    .map(|p| match p {
                        LispVal::Sym(s) => Ok(s.clone()),
                        _ => Err("lambda param must be symbol".into()),
                    })
                    .collect::<Result<_, String>>()?;
                // Wrap multi-expression bodies in (begin ...)
                let body = if a.len() == 2 {
                    a[1].clone()
                } else {
                    LispVal::List(
                        std::iter::once(LispVal::Sym("begin".into()))
                            .chain(a[1..].iter().cloned())
                            .collect(),
                    )
                };
                self.emit_lambda(&param_names, &body)
            }
            // Polymorphic `+` (TASK-concat-bug.md, testnet 2026-09-02): the
            // checker types str+str as concat and TS host-result vars survive
            // lowering as generic (+ …); the old unconditional tagged add
            // corrupted string descriptors (prefix-NUL concats / tagged-ptr
            // leaks on testnet). emit_poly_add keeps num+num bit-identical
            // (fold_binop fast path) and diverts TAG_STR operands to a
            // runtime-heap concat.
            "+" => self.emit_poly_add(a),
            "*" => self.fold_binop(a, Instruction::I64Mul, 1),
            "-" if a.len() == 1 => {
                let mut v = vec![Instruction::I64Const(0)];
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_checked_sub()); // 0 - x, traps on MIN
                v.extend(self.emit_checked_retag()); // -(-2^60) leaves payload range
                Ok(v)
            }
            "-" => self.fold_binop(a, Instruction::I64Sub, i64::MIN as _),
            "/" => self.fold_binop_safe(a, Instruction::I64DivS, i64::MIN as _, true),
            "mod" => {
                let mut v = self.expr(&a[0])?;
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_safe_rem());
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "wrap-add" => self.fold_binop_wrapping(a, Instruction::I64Add, 0),
            "wrap-sub" => self.fold_binop_wrapping(a, Instruction::I64Sub, 0),
            "wrap-mul" => self.fold_binop_wrapping(a, Instruction::I64Mul, 1),
            "muldiv" if a.len() == 3 => {
                // (muldiv a b c) → (a*b)/c with 128-bit intermediate
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[2])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_muldiv());
                Ok(v)
            }
            "isqrt" if a.len() == 1 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_isqrt());
                Ok(v)
            }
            "ctz" if a.len() == 1 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_ctz());
                Ok(v)
            }
            // ── Linear memory struct intrinsics ──
            "malloc" if a.len() == 1 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_malloc());
                Ok(v)
            }
            "store_i64" if a.len() == 3 => {
                // (store_i64 ptr byte_offset value) → nil
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[2])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_store_i64());
                Ok(v)
            }
            "load_i64" if a.len() == 2 => {
                // (load_i64 ptr byte_offset) → tagged value
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_load_i64());
                Ok(v)
            }
            "itoa" if a.len() == 1 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_itoa());
                Ok(v)
            }
            // ── Bitwise intrinsics (untagged, return tagged) ──
            "shl" if a.len() == 2 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64Shl);
                // shl is the only bitop whose result can escape the 61-bit
                // payload range (band/bor/bnot/shr outputs stay within input
                // range). Trap instead of silently re-tagging a wrapped value.
                v.extend(self.emit_tag_num_checked());
                Ok(v)
            }
            "shr" if a.len() == 2 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64ShrU);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "band" if a.len() == 2 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64And);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "bor" if a.len() == 2 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "bnot" if a.len() == 1 => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(-1));
                v.push(Instruction::I64Xor);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "abs" => {
                let temp = self.local_idx("__abs_tmp");
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                // SIGNED untag (i64.shr_s) — emit_untag is unsigned, which turns
                // tagged negatives into huge positives so the <0 check never fires
                // and abs(-5) round-trips to -5
                v.push(Instruction::I64Const(3));
                v.push(Instruction::I64ShrS);
                v.push(Instruction::LocalTee(temp));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64LtS);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(temp));
                v.push(Instruction::I64Sub);
                v.push(Instruction::Else);
                v.push(Instruction::LocalGet(temp));
                v.push(Instruction::End);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "expt" => {
                // Math.pow lowering — integer square-and-multiply. Mirrors
                // dispatch_arithmetic::expt for the integral case; negative
                // exponents yield 0 in the wasm int path (no f64 here).
                if a.len() != 2 {
                    return Err("expt: need base and exponent".into());
                }
                let b_i = self.local_idx("__expt_b");
                let e_i = self.local_idx("__expt_e");
                let r_i = self.local_idx("__expt_r");
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(b_i));
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(e_i));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalSet(r_i));
                // while e > 0 { if e & 1 { r *= b } b *= b; e >>= 1 }
                v.push(Instruction::Block(BlockType::Empty));
                v.push(Instruction::Loop(BlockType::Empty));
                v.push(Instruction::LocalGet(e_i));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::BrIf(1));
                v.push(Instruction::LocalGet(e_i));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64And);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Mul);
                v.push(Instruction::LocalSet(r_i));
                v.push(Instruction::End);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Mul);
                v.push(Instruction::LocalSet(b_i));
                v.push(Instruction::LocalGet(e_i));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(e_i));
                v.push(Instruction::Br(0));
                v.push(Instruction::End); // loop
                v.push(Instruction::End); // block
                v.push(Instruction::LocalGet(r_i));
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "floor" | "ceiling" | "round" => {
                // Math.floor/ceil/round lowering — on the wasm int path these
                // are identity on a tagged int (untag → retag), matching the
                // signed-untag treatment abs uses.
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "max" => {
                if a.len() == 1 {
                    return self.expr(&a[0]);
                }
                let temp_a = self.local_idx("__max_a");
                let temp_b = self.local_idx("__max_b");
                let mut v = self.expr(&a[0])?;
                v.extend(self.emit_untag());
                for arg in &a[1..] {
                    v.push(Instruction::LocalSet(temp_a));
                    v.extend(self.expr(arg)?);
                    v.extend(self.emit_untag());
                    v.push(Instruction::LocalSet(temp_b));
                    // a >= b ? a : b
                    v.push(Instruction::LocalGet(temp_a));
                    v.push(Instruction::LocalGet(temp_b));
                    v.push(Instruction::I64GeS);
                    v.push(Instruction::If(BlockType::Result(ValType::I64)));
                    v.push(Instruction::LocalGet(temp_a));
                    v.push(Instruction::Else);
                    v.push(Instruction::LocalGet(temp_b));
                    v.push(Instruction::End);
                }
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "min" => {
                if a.len() == 1 {
                    return self.expr(&a[0]);
                }
                let temp_a = self.local_idx("__min_a");
                let temp_b = self.local_idx("__min_b");
                let mut v = self.expr(&a[0])?;
                v.extend(self.emit_untag());
                for arg in &a[1..] {
                    v.push(Instruction::LocalSet(temp_a));
                    v.extend(self.expr(arg)?);
                    v.extend(self.emit_untag());
                    v.push(Instruction::LocalSet(temp_b));
                    // a <= b ? a : b
                    v.push(Instruction::LocalGet(temp_a));
                    v.push(Instruction::LocalGet(temp_b));
                    v.push(Instruction::I64LeS);
                    v.push(Instruction::If(BlockType::Result(ValType::I64)));
                    v.push(Instruction::LocalGet(temp_a));
                    v.push(Instruction::Else);
                    v.push(Instruction::LocalGet(temp_b));
                    v.push(Instruction::End);
                }
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "str" => {
                // Compile-time string concatenation for literal args
                if a.is_empty() {
                    return Ok(vec![Instruction::I64Const(TAG_NIL)]);
                }
                if a.len() == 1 {
                    return self.expr(&a[0]);
                }
                // Try compile-time concatenation
                let mut result_bytes: Vec<u8> = Vec::new();
                let mut all_const = true;
                for arg in a {
                    match arg {
                        LispVal::Str(s) => result_bytes.extend(s.as_bytes()),
                        LispVal::Num(n) => result_bytes.extend(n.to_string().as_bytes()),
                        LispVal::Bool(b) => result_bytes.extend(b.to_string().as_bytes()),
                        _ => {
                            all_const = false;
                            break;
                        }
                    }
                }
                if all_const {
                    // Emit as a single string literal
                    let off = self.alloc_data(&result_bytes) as u64;
                    let encoded = (off | ((result_bytes.len() as u64) << 32)) as i64;
                    let mut v = vec![Instruction::I64Const(encoded)];
                    v.extend(self.emit_tag_str());
                    return Ok(v);
                }
                // Runtime fallback: pairwise shared __str_concat CALLS
                // (2026-09-02). Was: inline emit_str_concat per pair — n-ary
                // (str ...) chains (TS template literals!) inlined ~700B ×
                // (n-1) copies per site; the TS twin wasm was +46% over lisp
                // almost entirely from this. Left-fold order preserved.
                let ci = self.ensure_str_concat_func();
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                for arg in &a[1..] {
                    v.extend(self.expr(arg)?);
                    v.push(Instruction::Call(crate::wasm_emit::USER_BASE | ci));
                }
                Ok(v)
            }
            ">" => self.cmp(a, Instruction::I64GtS),
            "<" => self.cmp(a, Instruction::I64LtS),
            ">=" => self.cmp(a, Instruction::I64GeS),
            "<=" => self.cmp(a, Instruction::I64LeS),
            "=" => self.eq(a),
            "!=" => self.neq(a),
            "and" => {
                if a.len() < 2 {
                    return Err("and: need at least 2 args".into());
                }
                if a.len() > 2 {
                    // n-ary desugar (2026-09-02): (and x1 x2 .. xn) →
                    // (and x1 (and x2 .. xn)). The bytecode interpreter has
                    // ALWAYS been n-ary; the emitter silently dropped
                    // operands 3+ — a live footgun caught in nostr-gov
                    // (act="unp" died ERR_ACTION_UNKNOWN).
                    let mut acc = a[a.len() - 1].clone();
                    for x in a[1..a.len() - 1].iter().rev() {
                        acc = LispVal::List(vec![LispVal::Sym("and".into()), x.clone(), acc]);
                    }
                    return self.expr(&LispVal::List(vec![
                        LispVal::Sym("and".into()),
                        a[0].clone(),
                        acc,
                    ]));
                }
                let tmp = self.local_idx("__and_val");
                let mut v = self.expr(&a[0])?;
                v.push(Instruction::LocalSet(tmp)); // save first value
                v.push(Instruction::LocalGet(tmp)); // reload for truthiness check
                v.extend(self.emit_cond_branch());
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.extend(self.expr(&a[1])?);
                v.push(Instruction::Else);
                v.push(Instruction::LocalGet(tmp)); // return first value if falsy
                v.push(Instruction::End);
                Ok(v)
            }
            "or" => {
                if a.len() < 2 {
                    return Err("or: need at least 2 args".into());
                }
                if a.len() > 2 {
                    let mut acc = a[a.len() - 1].clone();
                    for x in a[1..a.len() - 1].iter().rev() {
                        acc = LispVal::List(vec![LispVal::Sym("or".into()), x.clone(), acc]);
                    }
                    return self.expr(&LispVal::List(vec![
                        LispVal::Sym("or".into()),
                        a[0].clone(),
                        acc,
                    ]));
                }
                let tmp = self.local_idx("__or_val");
                let mut v = self.expr(&a[0])?;
                v.push(Instruction::LocalSet(tmp)); // save first value
                v.push(Instruction::LocalGet(tmp)); // reload for truthiness check
                v.extend(self.emit_cond_branch());
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::LocalGet(tmp)); // return first value if truthy
                v.push(Instruction::Else);
                v.extend(self.expr(&a[1])?);
                v.push(Instruction::End);
                Ok(v)
            }
            "not" => {
                let mut v = self.expr(&a[0])?;
                v.extend(self.emit_is_truthy());
                // invert: 1 → 0, 0 → 1
                v.push(Instruction::I64Eqz);
                v.push(Instruction::I64ExtendI32U); // i32 → i64 for emit_tag_bool
                v.extend(self.emit_tag_bool());
                Ok(v)
            }
            "if" => {
                let mut v = Vec::new();
                // if: HARD ARITY CAP (2026-10-15) — mirrors infer_if in the type
                // checker. The emitter reads at most (cond then else); a misplaced
                // close-paren that mis-nests a let*/begin body under the if lands
                // here with extra args, which were SILENTLY DROPPED — flipping which
                // arm runs while the code still compiles (the CLMM v5 swap-arc bug
                // class). Fail loudly instead.
                if a.len() > 3 {
                    return Err(format!(
                        "if: expected (if cond then [else]), got {} positional forms — \
                         a misplaced ')' likely nested extra forms under the if",
                        a.len()
                    ));
                }
                // cond fast path (2026-09-14, gas): numeric comparison conds
                // branch directly on the raw i32 — skip the Bool re-tag +
                // truthiness dispatch (same rationale as the while fast path)
                let cmp_op = match &a[0] {
                    LispVal::List(items) if items.len() == 3 => match &items[0] {
                        LispVal::Sym(s) => match s.as_str() {
                            "<" => Some(Instruction::I64LtS),
                            "<=" => Some(Instruction::I64LeS),
                            ">" => Some(Instruction::I64GtS),
                            ">=" => Some(Instruction::I64GeS),
                            _ => None,
                        },
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(op) = cmp_op {
                    let LispVal::List(items) = &a[0] else {
                        unreachable!()
                    };
                    v.extend(self.expr(&items[1])?);
                    v.extend(self.emit_untag());
                    v.extend(self.expr(&items[2])?);
                    v.extend(self.emit_untag());
                    v.push(op);
                } else {
                    // (= a b)/(!= a b) numeric: TAGGED-direct compare (see
                    // while arm) — no untags, no __h_val_eq call
                    let eq_direct = match &a[0] {
                        LispVal::List(items) if items.len() == 3 => match &items[0] {
                            LispVal::Sym(s) if s == "=" || s == "!=" => {
                                if self.expr_is_numeric(&items[1])
                                    && self.expr_is_numeric(&items[2])
                                {
                                    Some(if s == "=" {
                                        Instruction::I64Eq
                                    } else {
                                        Instruction::I64Ne
                                    })
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(op) = eq_direct {
                        let LispVal::List(items) = &a[0] else {
                            unreachable!()
                        };
                        v.extend(self.expr(&items[1])?);
                        v.extend(self.expr(&items[2])?);
                        v.push(op);
                    } else {
                        // bare strict-numeric cond: falsy == {tagged 0} —
                        // i64.eqz + i32.eqz replaces the truthiness dispatch
                        let cond_raw_safe = self.expr_is_raw_safe(&a[0]);
                        v.extend(self.expr(&a[0])?);
                        if cond_raw_safe {
                            v.push(Instruction::I64Eqz);
                            v.push(Instruction::I32Eqz);
                        } else {
                            v.extend(self.emit_cond_branch());
                        }
                    }
                }
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.extend(self.expr(&a[1])?);
                v.push(Instruction::Else);
                if a.len() > 2 {
                    v.extend(self.expr(&a[2])?);
                } else {
                    v.push(Instruction::I64Const(TAG_NIL));
                }
                v.push(Instruction::End);
                Ok(v)
            }
            "default" => {
                // (default e1 e2) — e1 if non-nil else e2; e1 evaluated once.
                if a.len() != 2 {
                    return Err("default: need 2 args (value, fallback)".into());
                }
                let tmp = self.local_idx("__deflt");
                let mut v = self.expr(&a[0])?;
                v.push(Instruction::LocalSet(tmp));
                v.push(Instruction::LocalGet(tmp));
                v.push(Instruction::I64Const(TAG_NIL));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.extend(self.expr(&a[1])?);
                v.push(Instruction::Else);
                v.push(Instruction::LocalGet(tmp));
                v.push(Instruction::End);
                Ok(v)
            }
            "cond" => {
                // (cond (test1 val1 ...) (test2 val2 ...) ... (else valN ...))
                // Supports implicit begin in clause bodies (multiple values after test)
                if a.is_empty() {
                    return Ok(vec![Instruction::I64Const(TAG_NIL)]);
                }
                let mut v = Vec::new();
                let mut clauses: Vec<&[LispVal]> = Vec::new();
                for clause in a.iter() {
                    if let LispVal::List(items) = clause {
                        clauses.push(&items[..]);
                    }
                }
                // Build from last clause to first
                let mut else_val = vec![Instruction::I64Const(TAG_NIL)];
                for clause in clauses.iter().rev() {
                    if clause.len() >= 2 {
                        if let LispVal::Sym(s) = &clause[0] {
                            if s == "else" {
                                // Implicit begin for else body
                                let body: Vec<Instruction<'static>> = clause[1..]
                                    .iter()
                                    .enumerate()
                                    .map(|(i, x)| {
                                        let mut inner = self.expr(x).unwrap_or_default();
                                        if i < clause.len() - 2 {
                                            inner.push(Instruction::Drop);
                                        }
                                        inner
                                    })
                                    .flatten()
                                    .collect();
                                else_val = body;
                                continue;
                            }
                        }
                        let mut new_else = Vec::new();
                        new_else.extend(self.expr(&clause[0])?);
                        new_else.extend(self.emit_cond_branch());
                        new_else.push(Instruction::If(BlockType::Result(ValType::I64)));
                        // Implicit begin: compile all body expressions, drop intermediates, keep last
                        let body_exprs = &clause[1..];
                        for (i, x) in body_exprs.iter().enumerate() {
                            new_else.extend(self.expr(x)?);
                            if i < body_exprs.len() - 1 {
                                new_else.push(Instruction::Drop);
                            }
                        }
                        new_else.push(Instruction::Else);
                        new_else.extend(else_val);
                        new_else.push(Instruction::End);
                        else_val = new_else;
                    }
                }
                v.extend(else_val);
                Ok(v)
            }
            "begin" | "progn" => {
                let mut v = Vec::new();
                for (i, x) in a.iter().enumerate() {
                    v.extend(self.expr(x)?);
                    if i < a.len() - 1 {
                        v.push(Instruction::Drop);
                    }
                }
                Ok(v)
            }
            "assert" => {
                // (assert cond ?msg) — trap if cond is falsy
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_is_truthy()); // → i64 (truthy=1, falsy=0)
                v.push(Instruction::I32WrapI64); // i64 → i32
                v.push(Instruction::I32Eqz); // if NOT truthy → i32
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::Unreachable);
                v.push(Instruction::End);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "assert-equal" if a.len() == 2 => {
                // (assert-equal expected actual) — compare two values, trap if not equal
                let expected = self.local_idx("__assert_expected");
                let actual = self.local_idx("__assert_actual");
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?); // expected
                v.push(Instruction::LocalSet(expected));
                v.extend(self.expr(&a[1])?); // actual
                v.push(Instruction::LocalSet(actual));
                // Compare: if expected != actual, trap
                v.push(Instruction::LocalGet(expected));
                v.push(Instruction::LocalGet(actual));
                v.push(Instruction::I64Ne);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::Unreachable); // test failure
                v.push(Instruction::End);
                // Return nil (assert passed)
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "assert-true" if a.len() == 1 => {
                // (assert-true expr) — evaluate, trap if falsy
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_is_truthy());
                v.push(Instruction::I32Eqz); // if NOT truthy
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::Unreachable);
                v.push(Instruction::End);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "assert-raises" if a.len() == 1 => {
                // (assert-raises expr) — expect the expression to trap
                // In WASM we can't catch traps, so we compile the body
                // and check if it would trap (best-effort: just compile it normally;
                // the test harness checks the WASM exit code)
                // For now: emit the expr, drop result, return nil
                // The test runner catches the trap externally
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "quote" => {
                // (quote datum) — self-evaluating literal data. Only
                // literal datums (nil/bool/num/str) — quoted structures
                // would need runtime construction (not M1).
                if a.len() != 1 {
                    return Err("quote: exactly one datum".into());
                }
                match &a[0] {
                    LispVal::Nil | LispVal::Bool(_) | LispVal::Num(_) | LispVal::Str(_) => {
                        self.expr(&a[0])
                    }
                    _ => Err("quote: only literal data (nil/bool/num/str)".into()),
                }
            }
            "let" | "let*" => {
                let mut v = Vec::new();
                // Each binding gets a FRESH local slot; outer mappings are
                // saved and restored after the body. Without this, shadowing
                // (let ((a ...)) inside a scope that already has a) clobbers
                // the outer binding permanently — interp has proper lexical
                // scope (e26 differential).
                let mut saved: Vec<(String, Option<u32>)> = Vec::new();
                // numeric-provenance shadow tracking (see numeric_locals)
                let mut saved_num: Vec<(String, bool)> = Vec::new();
                // limb-pair shadow tracking (see limb_locals.rs, 2026-09-15)
                let mut saved_limb: Vec<(String, Option<(u32, u32)>)> = Vec::new();
                if let LispVal::List(bs) = &a[0] {
                    for b in bs {
                        if let LispVal::List(p) = b {
                            if p.len() == 2 {
                                if let LispVal::Sym(n) = &p[0] {
                                    // u128 Level 1 limb locals: the binding is
                                    // a (lo, hi) i64 pair when the pre-scan proved
                                    // every store u128-pure. Init compiles in the
                                    // OUTER scope first (let* semantics — the
                                    // mapping inserts only after), and the name is
                                    // NOT registered in `locals` (reads resolve
                                    // through limb_slots in the Sym arm).
                                    if self.limb_eligible.contains(n)
                                        && !self.captured_map.contains_key(n)
                                    {
                                        // limb names are never numeric-provenance
                                        // (function-wide store purity guarantees
                                        // it; this is belt-and-braces — a numeric
                                        // fast-path read of a limb local would
                                        // mis-add the materialized TAG_STR)
                                        self.numeric_locals.remove(n);
                                        let lo = self.free_locals.pop().unwrap_or(self.next_local);
                                        if lo == self.next_local {
                                            self.next_local += 1;
                                            self.local_type_map.push(ValType::I64);
                                        }
                                        let hi = self.free_locals.pop().unwrap_or(self.next_local);
                                        if hi == self.next_local {
                                            self.next_local += 1;
                                            self.local_type_map.push(ValType::I64);
                                        }
                                        let init = self.emit_u128_val(&p[1], lo, hi)?;
                                        let old = self.limb_slots.remove(n);
                                        self.limb_slots.insert(n.clone(), (lo, hi));
                                        saved_limb.push((n.clone(), old));
                                        saved_num
                                            .push((n.clone(), self.numeric_locals.contains(n)));
                                        v.extend(init);
                                        continue;
                                    }
                                    // INIT FIRST, then bind: let* inits evaluate in
                                    // the OUTER scope — binding the name before
                                    // compiling the init made (let* ((x (+ x 1))))
                                    // read its own fresh zero-initialized slot
                                    // (returned 1, not 2). Fix 2026-09-05.
                                    let init_is_num = self.expr_is_numeric(&p[1]);
                                    saved_num.push((n.clone(), self.numeric_locals.contains(n)));
                                    if init_is_num {
                                        self.numeric_locals.insert(n.clone());
                                    } else {
                                        self.numeric_locals.remove(n);
                                    }
                                    let init = self.expr(&p[1])?;
                                    let old = self.locals.get(n).copied();
                                    let i = self.free_locals.pop().unwrap_or(self.next_local);
                                    if i == self.next_local {
                                        self.next_local += 1;
                                        self.local_type_map.push(ValType::I64);
                                    }
                                    self.locals.insert(n.clone(), i);
                                    saved.push((n.clone(), old));
                                    v.extend(init);
                                    v.push(Instruction::LocalSet(i));
                                    // fresh binding = fresh string value — any
                                    // memoized u128 limbs for this name (an
                                    // outer binding's, or a re-let) are stale
                                    self.emit_parse_cache_invalidate(&mut v, n);
                                }
                            }
                        }
                    }
                }
                // Implicit begin: evaluate all body expressions, drop intermediates, keep last
                let body_exprs = &a[1..];
                if body_exprs.is_empty() {
                    // Empty let body → push nil
                    v.push(Instruction::I64Const(TAG_NIL));
                } else {
                    for (i, x) in body_exprs.iter().enumerate() {
                        v.extend(self.expr(x)?);
                        if i < body_exprs.len() - 1 {
                            v.push(Instruction::Drop);
                        }
                    }
                }
                // restore outer scope mappings; release shadow slots; restore
                // numeric-provenance flags for shadowed names; restore limb
                // pair mappings (u128 Level 1). Parse-cache (L1.5): every
                // name bound by THIS let leaves scope — drop its entry so an
                // inner binding's cached limbs can never alias a same-named
                // outer binding (the outer one re-parses once on next use).
                for ((n, old), (_, was_num)) in
                    saved.into_iter().rev().zip(saved_num.into_iter().rev())
                {
                    // names bound by THIS let leave scope — clear their memo
                    // so an inner binding's limbs can never alias a
                    // same-named outer binding (the outer one re-parses once)
                    self.emit_parse_cache_invalidate(&mut v, &n);
                    match old {
                        Some(prev) => {
                            self.locals.insert(n.clone(), prev);
                        }
                        None => {
                            if let Some(slot) = self.locals.remove(&n) {
                                self.free_locals.push(slot);
                            }
                        }
                    }
                    if was_num {
                        self.numeric_locals.insert(n);
                    } else {
                        self.numeric_locals.remove(&n);
                    }
                }
                self.limb_restore(saved_limb);
                Ok(v)
            }
            "loop" => {
                // Compile loop/recur using direct emit_define + call:
                // 1. Replace (recur val...) → (__loop_N val...) in body
                // 2. Detect free vars from enclosing scope, add as extra params
                // 3. Emit define __loop_N as a real function (gets TCO)
                // 4. Emit the call with initial values + free var values
                let loop_n = format!("__loop_{}", self.lambda_counter);
                self.lambda_counter += 1;
                // Collect var names and inits
                let mut var_inits: Vec<(String, LispVal)> = Vec::new();
                if let LispVal::List(bs) = &a[0] {
                    for b in bs {
                        if let LispVal::List(p) = b {
                            if p.len() == 2 {
                                if let LispVal::Sym(n) = &p[0] {
                                    var_inits.push((n.clone(), p[1].clone()));
                                }
                            }
                        }
                    }
                }
                let var_names: Vec<String> = var_inits.iter().map(|(n, _)| n.clone()).collect();
                // Hard-validate recur tail positions BEFORE the rewrite pass:
                // non-tail (recur ...) used to be silently rewritten into a
                // plain __loop_N call (stack-growing, wrong value semantics).
                // GAPS t21 — must be a compile error on BOTH paths.
                let pre_body = if a.len() == 2 {
                    a[1].clone()
                } else {
                    LispVal::List(
                        vec![LispVal::Sym("begin".into())]
                            .into_iter()
                            .chain(a[1..].iter().cloned())
                            .collect(),
                    )
                };
                crate::bytecode::validate_recur_tails(&pre_body, var_names.len())?;
                // Replace (recur val...) in body with (__loop_N val...) — direct self-call for TCO
                let mut body_exprs: Vec<LispVal> = a[1..].to_vec();
                for expr in &mut body_exprs {
                    self.replace_recur(expr, &loop_n, &var_names);
                }
                let loop_body = if body_exprs.len() == 1 {
                    body_exprs.into_iter().next().unwrap()
                } else {
                    LispVal::List(
                        vec![LispVal::Sym("begin".into())]
                            .into_iter()
                            .chain(body_exprs)
                            .collect(),
                    )
                };
                // Find free vars in loop body that aren't loop params — these come from enclosing scope
                let loop_var_set: HashSet<String> = var_names.iter().cloned().collect();
                let free_vars: Vec<String> = self
                    .free_vars(&loop_body, &loop_var_set)
                    .into_iter()
                    .filter(|v| v != &loop_n)
                    .collect();
                // Full param list: loop vars + free vars
                let mut all_params = var_names.clone();
                all_params.extend(free_vars.iter().cloned());
                // Update recur calls to also pass free vars through
                // (recur was already replaced with (__loop_N loop_var_vals...))
                // Now we need to add free var references after the loop var args
                let mut loop_body = loop_body;
                self.patch_recur_with_free_vars(&mut loop_body, &loop_n, &free_vars);
                // Emit __loop_N as a proper function (with TCO)
                // Save emitter state (emit_define clears locals, changes current_func, etc.)
                let saved_locals = self.locals.clone();
                let saved_next_local = self.next_local;
                let saved_func = self.current_func.clone();
                let saved_param_count = self.current_param_count;
                let saved_gas_local = self.gas_local;
                let saved_while_id = self.while_id.get();
                let saved_type_map = self.local_type_map.clone();
                let saved_free_locals = self.free_locals.clone();
                // parse_cache entries allocated inside the lifted __loop_N
                // are numbered in ITS frame — the outer function's next use
                // of a same-named var would emit LocalGet on an index out of
                // the outer frame's range (wasm validate: "local variable out
                // of range"). Same for current_param_names (cleared by
                // emit_define, meaningless for the outer fn's tc sites).
                let saved_parse_cache = self.parse_cache.clone();
                let saved_param_names = self.current_param_names.clone();

                self.emit_define(&loop_n, &all_params, &loop_body)?;

                // Restore emitter state
                self.locals = saved_locals;
                self.next_local = saved_next_local;
                self.local_type_map = saved_type_map;
                self.free_locals = saved_free_locals;
                self.parse_cache = saved_parse_cache;
                self.current_param_names = saved_param_names;
                self.current_func = saved_func;
                self.current_param_count = saved_param_count;
                self.gas_local = saved_gas_local;
                self.while_id.set(saved_while_id);
                // Now emit the call: push init values + free var values, then call
                let func_idx = self
                    .funcs
                    .iter()
                    .position(|f| f.name == loop_n)
                    .ok_or_else(|| {
                        format!("loop: internal error: {} not found after define", loop_n)
                    })?;
                let mut v = Vec::new();
                for (_, init) in &var_inits {
                    v.extend(self.expr(init)?);
                }
                // Pass free vars (their current values from enclosing scope)
                for fv in &free_vars {
                    let idx = self
                        .locals
                        .get(fv)
                        .ok_or_else(|| format!("loop: free var '{}' not in locals", fv))?;
                    v.push(Instruction::LocalGet(*idx));
                }
                v.push(Instruction::Call(USER_BASE | func_idx as u32));
                Ok(v)
            }
            "recur" => {
                // recur should have been replaced by replace_recur in loop desugar
                // (or rejected by validate_recur_tails). If we get here, recur
                // is used outside a loop / outside direct tail position.
                Err(
                    "compile error: recur used outside of a loop (or not in direct tail position)"
                        .into(),
                )
            }
            "while" => {
                let id = self.while_id.get();
                self.while_id.set(id + 1);
                let mut v = Vec::new();
                // LICM for loop-invariant cond reads (2026-09-14, gas):
                // (while (< i (vec-length a)) …) re-evaluates the length
                // CALL every iteration — the classic TS array-loop shape.
                // If the operand is a local never set!-ed in the body, hoist
                // the call into a temp before the loop. Only vec-length is
                // hoisted (pure, non-trapping on arrays, result tagged-num).
                let cond_licm = hoist_cond_reads(&a[0], &a[1..]);
                if !cond_licm.hoists.is_empty() {
                    for (i, (_, src)) in cond_licm.hoists.iter().enumerate() {
                        let tmp = self.local_idx(&format!("__licm_{}", i));
                        v.extend(self.expr(src)?);
                        v.push(Instruction::LocalSet(tmp));
                    }
                }
                let a0 = cond_licm.cond;
                let mut a = a.to_vec();
                a[0] = a0.clone();
                let a: &[LispVal] = &a;
                // block $exit (result i64)
                v.push(Instruction::Block(BlockType::Result(ValType::I64)));
                // loop $loop
                v.push(Instruction::Loop(BlockType::Empty));
                // (= a b) / (!= a b) fast path (2026-09-14, gas): TAGGED-direct
                // compare — no untags (tagged equality == numeric equality for
                // the {Num, Nil} mixes numeric provenance permits). Was a CALL
                // to the structural __h_val_eq helper + truthiness dispatch.
                let eq_op_direct = match &a[0] {
                    LispVal::List(items) if items.len() == 3 => match &items[0] {
                        LispVal::Sym(s) if s == "=" || s == "!=" => {
                            if self.expr_is_numeric(&items[1]) && self.expr_is_numeric(&items[2]) {
                                Some(if s == "=" {
                                    Instruction::I64Eq
                                } else {
                                    Instruction::I64Ne
                                })
                            } else {
                                None
                            }
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(op) = eq_op_direct {
                    let LispVal::List(items) = &a[0] else {
                        unreachable!()
                    };
                    v.extend(self.expr(&items[1])?);
                    v.extend(self.expr(&items[2])?);
                    v.push(op);
                    // exit when the comparison is FALSE
                    v.push(Instruction::I32Eqz);
                    v.push(Instruction::If(BlockType::Empty));
                    v.push(Instruction::I64Const(TAG_NIL));
                    v.push(Instruction::Br(2)); // br $exit with i64
                    v.push(Instruction::End);
                } else {
                    let cmp_op = match &a[0] {
                        LispVal::List(items) if items.len() == 3 => match &items[0] {
                            LispVal::Sym(s) => match s.as_str() {
                                "<" => Some(Instruction::I64LtS),
                                "<=" => Some(Instruction::I64LeS),
                                ">" => Some(Instruction::I64GtS),
                                ">=" => Some(Instruction::I64GeS),
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(op) = cmp_op {
                        let LispVal::List(items) = &a[0] else {
                            unreachable!()
                        };
                        v.extend(self.expr(&items[1])?);
                        v.extend(self.emit_untag());
                        v.extend(self.expr(&items[2])?);
                        v.extend(self.emit_untag());
                        v.push(op);
                        // exit when the comparison is FALSE
                        v.push(Instruction::I32Eqz);
                        v.push(Instruction::If(BlockType::Empty));
                        v.push(Instruction::I64Const(TAG_NIL));
                        v.push(Instruction::Br(2)); // br $exit with i64
                        v.push(Instruction::End);
                    } else {
                        // cond — generic tagged truthiness. Bare-numeric fast
                        // path (2026-09-14, gas): a strict-numeric cond's falsy
                        // set is exactly {tagged 0} — i64.eqz replaces the
                        // triple-tag dispatch (~11 instrs saved per iteration).
                        // POLARITY FIX (2026-10-10): the fast path must NOT
                        // take the shared I32Eqz below — I64Eqz already yields
                        // if-ready 0/1, and stacking I32Eqz inverted the
                        // branch (loop EXITED when the cond was truthy, ran
                        // forever on 0). Dormant since 2026-09-14: every TS
                        // loop cond was a comparison (cmp path); while(s) —
                        // lowered to (str-length s) for string truthiness —
                        // is the first real bare-raw cond. Caught by the
                        // t5 string-truthiness probes.
                        let cond_raw_safe = self.expr_is_raw_safe(&a[0]);
                        v.extend(self.expr(&a[0])?);
                        if cond_raw_safe {
                            v.push(Instruction::I64Eqz);
                        } else {
                            v.extend(self.emit_is_truthy());
                            v.push(Instruction::I32WrapI64);
                            v.push(Instruction::I32Eqz);
                        }
                        // if !cond → exit with tagged nil
                        v.push(Instruction::If(BlockType::Empty));
                        v.push(Instruction::I64Const(TAG_NIL));
                        v.push(Instruction::Br(2)); // br $exit with i64
                        v.push(Instruction::End); // if — no else needed
                    }
                } // end eq-direct / cmp / generic cond dispatch
                  // body
                for x in &a[1..] {
                    v.extend(self.expr(x)?);
                    v.push(Instruction::Drop);
                }
                // Parse-cache staleness on loop-back (2026-10-10): a body
                // `set!` whose cache entry is first allocated AFTER the set!
                // site emitted no flag-clear (lazy invalidation), so the
                // first read inside iteration 1 memoizes limbs that every
                // later iteration re-serves — loop never converges (full
                // gas burn, silent wrong answer). Force-allocate + clear
                // memos for every set!-target at the loop-back, same
                // medicine as the TC loop-back (mod.rs, 2026-10-06).
                let mut set_targets = std::collections::HashSet::new();
                collect_set_targets(&a[1..], &mut set_targets);
                // Sorted: HashSet order is nondeterministic run-to-run and
                // the emit-determinism fuzz demands byte-identical output.
                let mut names: Vec<String> = set_targets.into_iter().collect();
                names.sort();
                self.emit_parse_cache_invalidate_names(&mut v, &names);
                // loop back
                v.push(Instruction::Br(0)); // br $loop
                v.push(Instruction::End); // loop
                                          // unreachable — loop either exits via br 1 or loops forever
                v.push(Instruction::I64Const(TAG_NIL)); // fallback (unreachable in practice)
                v.push(Instruction::End); // block
                Ok(v)
            }
            "set!" => {
                let LispVal::Sym(n) = &a[0] else {
                    return Err("set!: expected symbol".into());
                };
                // u128 Level 1 limb locals: set! to a limb-represented local
                // stores the (lo, hi) pair directly (no stringify). The
                // value must be u128-pure — guaranteed by the per-function
                // eligibility pre-scan (any non-pure store demotes the name
                // to a tagged slot everywhere in the function).
                if let Some(&(lo, hi)) = self.limb_slots.get(n) {
                    if self.captured_map.contains_key(n) {
                        return Err(format!("internal: limb local '{}' captured by closure", n));
                    }
                    let mut v = self.emit_u128_val(&a[1], lo, hi)?;
                    v.push(Instruction::I64Const(TAG_NIL));
                    return Ok(v);
                }
                // numeric-provenance maintenance: the union of a local's
                // assignments must be all-numeric for the fast path to be
                // sound — a non-numeric assignment demotes it
                let val_is_num = self.expr_is_numeric(&a[1]);
                // Value-define demotion (2026-10-15, exec-a b58 probes): the
                // first `set!` on a top-level `let` materializes it as a
                // function local — but that used to happen AFTER the RHS was
                // emitted, so a self-referencing RHS (`C = C + 1`) read the
                // name while neither the local nor the define's read path
                // could see it → "undefined variable 'C'". Fix: demote
                // BEFORE the RHS, seeding the local from the define's value
                // (matches the interpreter's letrec binding — the memoized
                // define call yields the initialized value).
                let demoted_define = self.locals.get(n).is_none()
                    && !self.captured_map.contains_key(n)
                    && !self.limb_slots.contains_key(n)
                    && self.value_defines.contains(n);
                let idx = self.local_idx(n);
                let mut v = Vec::new();
                if demoted_define {
                    if let Some(pos) = self.funcs.iter().position(|f| &f.name == n) {
                        v.push(Instruction::Call(USER_BASE | pos as u32));
                        v.push(Instruction::LocalSet(idx));
                    }
                }
                v.extend(self.expr(&a[1])?);
                if let Some(&offset) = self.captured_map.get(n) {
                    // Captured variable — write back to closure heap slot
                    // so mutations are visible across calls and shared references.
                    // WASM i64.store: [i32 address, i64 value] → []
                    // Value is already on stack from expr(); need to save it,
                    // push address, then push value again.
                    let temp = self.next_local;
                    self.next_local += 1;
                    v.push(Instruction::LocalSet(temp)); // save value
                    v.push(Instruction::LocalGet(0)); // closure_ptr (i64)
                    v.push(Instruction::I32WrapI64); // → i32 address
                    v.push(Instruction::LocalGet(temp)); // restore value (i64)
                    let ma = wasm_encoder::MemArg {
                        offset: (offset as u64 * 8),
                        align: 3,
                        memory_index: 0,
                    };
                    v.push(Instruction::I64Store(ma));
                } else {
                    v.push(Instruction::LocalSet(idx));
                    if val_is_num {
                        self.numeric_locals.insert(n.clone());
                    } else {
                        self.numeric_locals.remove(n);
                    }
                }
                // Level 1.5 parse-cache invalidation: the local's string
                // value just changed — its memoized u128 limbs (if any) are
                // stale. First u128-op use after this re-parses.
                self.emit_parse_cache_invalidate(&mut v, n);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "for" => {
                // (for var start end body...)
                if a.len() < 4 {
                    return Err("for: need (for var start end body...)".into());
                }
                let LispVal::Sym(var) = &a[0] else {
                    return Err("for: var must be symbol".into());
                };
                let idx = self.local_idx(var);
                let mut v = Vec::new();
                // fresh binding — clear any memoized parse limbs
                self.emit_parse_cache_invalidate(&mut v, var);
                // init: var = start (untag for raw counter)
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(idx));
                // block (result i64) { loop { if (>= var end) break; body...; var += 1; br loop } }
                v.push(Instruction::Block(BlockType::Result(ValType::I64)));
                v.push(Instruction::Loop(BlockType::Empty));
                // condition: var >= end → exit (both untagged counters)
                v.push(Instruction::LocalGet(idx));
                v.extend(self.expr(&a[2])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64GeS);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::I64Const(TAG_NIL));
                v.push(Instruction::Br(2)); // exit block
                v.push(Instruction::End);
                // body expressions (drop all but last)
                for (i, x) in a[3..].iter().enumerate() {
                    v.extend(self.expr(x)?);
                    if i < a.len() - 4 {
                        v.push(Instruction::Drop);
                    }
                }
                v.push(Instruction::Drop); // drop body result
                                           // increment: var += 1
                v.push(Instruction::LocalGet(idx));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(idx));
                // Parse-cache staleness on loop-back — same hole as the
                // while arm (2026-10-10): force-allocate + clear memos for
                // every body set!-target so iteration N never re-serves
                // iteration-1 limbs.
                let mut set_targets = std::collections::HashSet::new();
                collect_set_targets(&a[3..], &mut set_targets);
                // Sorted (emit-determinism: HashSet order varies run-to-run)
                let mut names: Vec<String> = set_targets.into_iter().collect();
                names.sort();
                self.emit_parse_cache_invalidate_names(&mut v, &names);
                v.push(Instruction::Br(0)); // loop
                v.push(Instruction::End); // loop
                v.push(Instruction::I64Const(TAG_NIL)); // fallback
                v.push(Instruction::End); // block
                Ok(v)
            }
            "mem-set8!" => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Store8(wasm_encoder::MemArg {
                    offset: 0,
                    align: 0,
                    memory_index: 0,
                }));
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "ptr-add" => {
                if a.len() != 2 {
                    return Err("ptr-add: expected 2 args".into());
                }
                // Raw addition of two values returned as a tagged num. At the type
                // level one side is Ptr, but values are untagged i64 at runtime —
                // plain addition in both (ptr, num) and (num, ptr) orders.
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64Add);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "mem-get8" => {
                let mut v = self.expr(&a[0])?;
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Load8U(wasm_encoder::MemArg {
                    offset: 0,
                    align: 0,
                    memory_index: 0,
                }));
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "mem-set!" => {
                let mut v = Vec::new();
                v.extend(self.expr(&a[0])?);
                v.extend(self.emit_untag());
                // Bounds check: trap if addr falls in a protected region
                v.extend(self.emit_raw_write_bounds_check());
                v.push(Instruction::I32WrapI64);
                v.extend(self.expr(&a[1])?);
                v.extend(self.emit_untag());
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "mem-get" => {
                let mut v = self.expr(&a[0])?;
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "near/return_str" => {
                self.need_host(25);
                let packed = self.expr(&a[0])?;
                let raw = self.local_idx("__retstr_raw");
                let src_len = self.local_idx("__retstr_len");
                let src_ptr = self.local_idx("__retstr_ptr");
                let dst = self.local_idx("__retstr_dst");
                let out = self.local_idx("__retstr_out");
                let i = self.local_idx("__retstr_i");
                let b = self.local_idx("__retstr_b");
                let off = self.local_idx("__retstr_off");
                let tmp = self.local_idx("__retstr_tmp");
                let ma8 = wasm_encoder::MemArg { offset: 0, align: 0, memory_index: 0 };
                let hex_table_off = self.alloc_data(b"0123456789abcdef");
                let mut v = Vec::new();
                // [fix 2026-10-02 double-eval] Emit the argument ONCE into a
                // local, then extract len/ptr from the local. The old code
                // re-extended `packed` for the pointer — any effectful
                // argument (storage write, promise create) executed twice.
                v.extend(packed);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(raw));
                // [fix 2026-12-28 json-quote] NEAR/serde convention: a String
                // return value is JSON — bare (unquoted) bytes made every
                // JSON client (near-kit/near-cli JSON.parse) read bare
                // numeric-looking strings as f64s and silently corrupt
                // u128 view values (2.2e+23). Emit JSON-quoted+escaped
                // bytes: '"' escaped-body '"' (escape set: `"` and `\`
                // → \-prefixed; control bytes → \u00XX; size worst-case
                // len*6+2). Byte stores/loads use i32.store8/i32.load8_u —
                // no word-RMW, no shared scratch locals (the aligned-store
                // idiom's set+get pairs interact badly with local reuse).
                v.push(Instruction::LocalGet(raw));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(src_len));
                v.push(Instruction::LocalGet(raw));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(src_ptr));
                // dst = rtheap alloc len*6+2 (unique per call, escapes to host)
                v.push(Instruction::LocalGet(src_len));
                v.push(Instruction::I64Const(6));
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(2));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(tmp));
                v.extend(self.emit_rtheap_alloc(dst, tmp));
                // out = 0; i = 0
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalSet(out));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalSet(i));
                // opening quote
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Const(0x22));
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                // scan loop
                v.push(Instruction::Block(BlockType::Empty));
                v.push(Instruction::Loop(BlockType::Empty));
                v.push(Instruction::LocalGet(i));
                v.push(Instruction::LocalGet(src_len));
                v.push(Instruction::I64GeU);
                v.push(Instruction::BrIf(1));
                // b = src[i] (byte load)
                v.push(Instruction::LocalGet(src_ptr));
                v.push(Instruction::LocalGet(i));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Load8U(ma8));
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(b));
                // if (b == '"' | b == '\\') → "\" + b (escape is backslash + itself)
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I64Const(0x22));
                v.push(Instruction::I64Eq);
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I64Const(0x5C));
                v.push(Instruction::I64Eq);
                v.push(Instruction::I32Or);
                v.push(Instruction::If(BlockType::Empty));
                // "\\" then b
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Const(0x5C));
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                v.push(Instruction::Else);
                // else if b < 0x20 → "\\u00XX
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I64Const(0x20));
                v.push(Instruction::I64LtU);
                v.push(Instruction::If(BlockType::Empty));
                // "\\u00" prefix (4 bytes)
                for (k, c) in [(0u32, 0x5Cu64), (1, 0x75), (2, 0x30), (3, 0x30)] {
                    let _ = k;
                    v.push(Instruction::LocalGet(dst));
                    v.push(Instruction::LocalGet(out));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I32WrapI64);
                    v.push(Instruction::I32Const(c as i32));
                    v.push(Instruction::I32Store8(ma8));
                    v.push(Instruction::I64Const(1));
                    v.push(Instruction::LocalGet(out));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::LocalSet(out));
                }
                // hi nibble: hex_table[b >> 4]
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I64Const(4));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(hex_table_off as i64));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Load8U(ma8));
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(tmp));
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalGet(tmp));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                // lo nibble: hex_table[b & 0xF]
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I64Const(0x0F));
                v.push(Instruction::I64And);
                v.push(Instruction::I64Const(hex_table_off as i64));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Load8U(ma8));
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(tmp));
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalGet(tmp));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                v.push(Instruction::Else); // printable byte
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalGet(b));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                v.push(Instruction::End); // b<0x20
                v.push(Instruction::End); // quote/backslash
                // i += 1; loop
                v.push(Instruction::LocalGet(i));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(i));
                v.push(Instruction::Br(0));
                v.push(Instruction::End); // loop
                v.push(Instruction::End); // block
                // closing quote
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Const(0x22));
                v.push(Instruction::I32Store8(ma8));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(out));
                // raw = (out << 32) | dst → value_return
                v.push(Instruction::LocalGet(out));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(dst));
                v.push(Instruction::I64Or);
                v.push(Instruction::LocalSet(raw));
                v.push(Instruction::LocalGet(raw));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // len
                v.push(Instruction::LocalGet(raw));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // ptr
                v.push(Self::host_call(25)); // value_return
                                             // Set return flag so export wrapper skips its value_return
                v.push(Instruction::I64Const(1));
                v.push(Instruction::GlobalSet(RETURN_FLAG));
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "near/log_num" => {
                self.need_host(28);
                let num_expr = self.expr(&a[0])?;
                let _ma8 = wasm_encoder::MemArg {
                    offset: 0,
                    align: 0,
                    memory_index: 0,
                };
                let abs_val = self.local_idx("__logn_abs");
                let digit_count = self.local_idx("__logn_digits");
                let is_neg = self.local_idx("__logn_neg");
                let tmp_digit = self.local_idx("__logn_d");
                let ptr = self.local_idx("__logn_ptr");
                let mut v = Vec::new();
                v.extend(num_expr);
                // (2026-08-31) lisp numbers are TAGGED — untag before
                // digit conversion (5 printed as "40", 777 as "6216").
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(abs_val));
                v.push(Instruction::LocalGet(abs_val));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64LtS);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(is_neg));
                v.push(Instruction::LocalGet(is_neg));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(abs_val));
                v.push(Instruction::I64Sub);
                v.push(Instruction::Else);
                v.push(Instruction::LocalGet(abs_val));
                v.push(Instruction::End);
                v.push(Instruction::LocalSet(abs_val));
                v.push(Instruction::I64Const(4184));
                v.push(Instruction::LocalSet(ptr));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalSet(digit_count));
                v.push(Instruction::Block(BlockType::Empty));
                v.push(Instruction::Loop(BlockType::Empty));
                v.push(Instruction::LocalGet(abs_val));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::Br(2));
                v.push(Instruction::End);
                v.push(Instruction::LocalGet(abs_val));
                v.push(Instruction::I64Const(10));
                v.push(Instruction::I64RemS);
                v.push(Instruction::LocalSet(tmp_digit));
                v.push(Instruction::LocalGet(abs_val));
                v.push(Instruction::I64Const(10));
                v.push(Instruction::I64DivS);
                v.push(Instruction::LocalSet(abs_val));
                v.push(Instruction::LocalGet(ptr));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Sub);
                v.push(Instruction::LocalSet(ptr));
                v.push(Instruction::LocalGet(ptr));
                v.push(Instruction::LocalGet(tmp_digit));
                v.push(Instruction::I64Const(48));
                v.push(Instruction::I64Add);
                v.push(Instruction::I32WrapI64);
                v.extend(self.emit_safe_store8());
                v.push(Instruction::LocalGet(digit_count));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(digit_count));
                v.push(Instruction::Br(0));
                v.push(Instruction::End);
                v.push(Instruction::End);
                // Zero special case
                v.push(Instruction::LocalGet(digit_count));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::I64Const(4183));
                v.push(Instruction::LocalSet(ptr));
                v.push(Instruction::I64Const(4183));
                v.push(Instruction::I64Const(48));
                v.push(Instruction::I32WrapI64);
                v.extend(self.emit_safe_store8());
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalSet(digit_count));
                v.push(Instruction::End);
                // Negative prefix
                v.push(Instruction::LocalGet(is_neg));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::LocalGet(ptr));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Sub);
                v.push(Instruction::LocalSet(ptr));
                v.push(Instruction::LocalGet(ptr));
                v.push(Instruction::I64Const(45));
                v.push(Instruction::I32WrapI64);
                v.extend(self.emit_safe_store8());
                v.push(Instruction::LocalGet(digit_count));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(digit_count));
                v.push(Instruction::End);
                // log_utf8(count, ptr)
                v.push(Instruction::LocalGet(digit_count));
                v.push(Instruction::LocalGet(ptr));
                v.push(Self::host_call(28));
                v.push(Instruction::I64Const(0));
                Ok(v)
            }
            "near/current_account_id" => self.read_to_register(3, a),
            "near/signer_account_id" => self.read_to_register(4, a),
            "near/signer_account_pk" => self.read_to_register(5, a),
            "near/log_utf16" => {
                // (near/log_utf16 "string") — log UTF-16 string
                let msg = self.expr(&a[0])?;
                let mut v = Vec::new();
                v.extend(msg.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // len (in bytes, UTF-16 encoded)
                v.extend(msg);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // ptr
                self.need_host(29);
                v.push(Self::host_call(29)); // log_utf16
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "tick_to_sqrtPrice64" => {
                let addr_expr = self.expr(&a[0])?;
                let tick = self.expr(&a[1])?;
                let addr_i = self.local_idx("__tsp_a");
                let half_tick = self.local_idx("__tsp_ht");
                let is_odd = self.local_idx("__tsp_odd");
                let t_i = self.local_idx("__tsp_t");
                let neg_i = self.local_idx("__tsp_neg");
                let r_i = self.local_idx("__tsp_r");
                let b_i = self.local_idx("__tsp_b");
                let mut v = Vec::new();
                v.extend(addr_expr);
                v.push(Instruction::LocalSet(addr_i));
                v.extend(tick);
                v.push(Instruction::LocalSet(t_i));
                // Handle negative
                v.push(Instruction::LocalGet(t_i));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64LtS);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(neg_i));
                v.push(Instruction::LocalGet(neg_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::LocalGet(t_i));
                v.push(Instruction::I64Const(-1i64));
                v.push(Instruction::I64Mul);
                v.push(Instruction::LocalSet(t_i));
                v.push(Instruction::End);
                // Remember if odd: is_odd = tick & 1
                v.push(Instruction::LocalGet(t_i));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64And);
                v.push(Instruction::LocalSet(is_odd));
                // half_tick = tick >> 1
                v.push(Instruction::LocalGet(t_i));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(half_tick));
                // Compute 1.0001^half_tick in Q32.32
                // result = 1.0 in Q32.32 = 1 << 32
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalSet(r_i));
                // base = 1.0001 in Q32.32 = 0x100068DB8
                v.push(Instruction::I64Const(0x100068DB8));
                v.push(Instruction::LocalSet(b_i));
                // Loop: while half_tick > 0
                v.push(Instruction::Block(BlockType::Empty));
                v.push(Instruction::Loop(BlockType::Empty));
                v.push(Instruction::LocalGet(half_tick));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::Br(2));
                v.push(Instruction::End);
                // if half_tick & 1: r *= b
                v.push(Instruction::LocalGet(half_tick));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64And);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Mul);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(0xFFFF));
                v.push(Instruction::I64And);
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(0xFFFF));
                v.push(Instruction::I64And);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(r_i));
                v.push(Instruction::End);
                // b *= b (Q32.32 square)
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Mul);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(0xFFFF));
                v.push(Instruction::I64And);
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(0xFFFF));
                v.push(Instruction::I64And);
                v.push(Instruction::LocalGet(b_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(b_i));
                v.push(Instruction::LocalGet(half_tick));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(half_tick));
                v.push(Instruction::Br(0));
                v.push(Instruction::End); // loop
                v.push(Instruction::End); // block
                                          // If tick was odd: multiply by sqrt(1.0001) ≈ 1.00005 in Q32.32
                                          // 1.00005 * 2^32 = 4294970534 ≈ 0x1000068DA
                v.push(Instruction::LocalGet(is_odd));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(0x10000)); // 1.00005 hi
                v.push(Instruction::I64Mul);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(0x68DA)); // 1.00005 lo
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(0xFFFF));
                v.push(Instruction::I64And);
                v.push(Instruction::I64Const(0x10000)); // 1.00005 hi
                v.push(Instruction::I64Mul);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Add);
                v.push(Instruction::LocalSet(r_i));
                v.push(Instruction::End);
                // Invert if negative
                v.push(Instruction::LocalGet(neg_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(48));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64DivU);
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(r_i));
                v.push(Instruction::End);
                // Convert Q32.32 → Q64.64: shift left by 32
                v.push(Instruction::LocalGet(addr_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalGet(addr_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Const(8));
                v.push(Instruction::I32Add);
                v.push(Instruction::LocalGet(r_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            _ => Err("__not_handled__".into()),
        }
    }
}

// ── LICM: loop-invariant cond reads (2026-09-14) ──────────────────────────

/// Collect every symbol that is `set!`-ed anywhere in these forms
/// (recursively — nested begins/ifs/lets all count). Conservative: `let`
/// bindings of the same name are treated as assignments too (shadowing
/// changes the value the cond would read).
fn collect_set_targets(forms: &[LispVal], out: &mut std::collections::HashSet<String>) {
    for f in forms {
        if let LispVal::List(items) = f {
            if let Some(LispVal::Sym(head)) = items.first() {
                match head.as_str() {
                    "set!" | "=" => {
                        if let Some(LispVal::Sym(n)) = items.get(1) {
                            out.insert(n.clone());
                        }
                    }
                    "let" | "let*" => {
                        if let Some(LispVal::List(bs)) = items.get(1) {
                            for b in bs {
                                if let LispVal::List(p) = b {
                                    if let Some(LispVal::Sym(n)) = p.first() {
                                        out.insert(n.clone());
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            collect_set_targets(items, out);
        }
    }
}

struct CondHoist {
    cond: LispVal,
    /// (temp-name, original expr) pairs
    hoists: Vec<(String, LispVal)>,
}

/// Rewrite `cond`, hoisting `(vec-length Y)` subforms into fresh temps
/// when `Y` is a plain local never assigned in the loop body. Everything
/// else (calls, host reads, non-sym operands) stays put — conservative.
fn hoist_cond_reads(cond: &LispVal, body: &[LispVal]) -> CondHoist {
    let mut assigned = std::collections::HashSet::new();
    collect_set_targets(body, &mut assigned);
    let mut hoists: Vec<(String, LispVal)> = Vec::new();

    fn walk(
        e: &LispVal,
        assigned: &std::collections::HashSet<String>,
        hoists: &mut Vec<(String, LispVal)>,
    ) -> LispVal {
        let LispVal::List(items) = e else {
            return e.clone();
        };
        // hoistable shape: (vec-length Y) with Y an unassigned plain local
        if items.len() == 2 {
            if let (LispVal::Sym(h), LispVal::Sym(y)) = (&items[0], &items[1]) {
                if h == "vec-length" && !assigned.contains(y) {
                    let name = format!("__licm_{}", hoists.len());
                    hoists.push((name.clone(), e.clone()));
                    return LispVal::Sym(name);
                }
            }
        }
        // recurse into subforms
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            out.push(walk(it, assigned, hoists));
        }
        LispVal::List(out)
    }

    let cond2 = walk(cond, &assigned, &mut hoists);
    CondHoist {
        cond: cond2,
        hoists,
    }
}
