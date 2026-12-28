use super::*;
use wasm_encoder::{BlockType, Instruction, MemArg, ValType};

impl WasmEmitter {
    /// Ops that mutate contract storage through the NEAR host (storage_write
    /// / storage_remove). Every one of them must invalidate the storage-read
    /// memo cache — the central hook in `call()` appends the flush.
    pub(crate) fn is_storage_write_op(op: &str) -> bool {
        matches!(
            op,
            "near/storage_set"
                | "near/storage_write"
                | "near/storage_remove"
                | "near/store"
                | "near/remove"
                | "near/store_num"
                | "near/kv"
                | "near/kstore"
                | "near/store-deposit"
                | "near/store-bytes"
                | "u128/store_storage"
                | "near/store_u128"
        )
    }

    /// Cache invalidation: slot i is valid iff i < count, so a single store
    /// of 0 to the count word empties the whole table. Appended after every
    /// storage-write op's emitted code (value on the stack is undisturbed).
    pub(crate) fn emit_storage_cache_flush(v: &mut Vec<Instruction<'static>>) {
        v.push(Instruction::I32Const(CACHE_COUNT_ADDR as i32));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::I64Store(MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
    }

    /// Emit the cache lookup for the key in local `k` (tagged Str).
    /// On hit: `res_l` = cached tagged value, `hit_l` = 1.
    /// On miss: `hit_l` = 0 (caller runs the host read + insert).
    /// Key compare is EXACT: length filter, 8-byte chunks over len>>3, then
    /// byte-wise tail — never reads past either key, so adjacent-memory
    /// garbage can only cause a false MISS (safe), never a false hit.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn emit_storage_cache_lookup(
        &mut self,
        k: u32,
        res_l: u32,
        hit_l: u32,
        cnt_l: u32,
        idx_l: u32,
        slot_l: u32,
        j_l: u32,
        eq_l: u32,
        klen_l: u32,
        kptr_l: u32,
        tail_l: u32,
    ) -> Result<Vec<Instruction<'static>>, String> {
        // Reserve the cache region from the static data allocator, so no
        // data segment can ever land inside [CACHE_COUNT_ADDR, CACHE_END).
        // Lazy (first cached storage_get) on purpose: wasi/p2 builds flip
        // wasi_mode after construction and their outlayer heap_bufs live at
        // 131072+512n — they never reach this arm and keep the low base.
        if self.next_data_offset < CACHE_END {
            if self.next_data_offset as i64 > CACHE_COUNT_ADDR {
                // >128KB of literals were already placed below the region's
                // end — a data segment would overlap the slot table. Fail
                // loudly rather than corrupt the cache at instantiation.
                return Err(format!(
                    "storage cache region overflow: data at {} overlaps [{}..{}]",
                    self.next_data_offset, CACHE_COUNT_ADDR, CACHE_END
                ));
            }
            self.next_data_offset = CACHE_END;
        }
        let ma8 = MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        };
        let ma0 = MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        };
        let mut v = Vec::new();
        // klen = raw(k) >> 32 ; kptr = (u32)raw(k)
        v.push(Instruction::LocalGet(k));
        v.extend(self.emit_untag());
        v.push(Instruction::I64Const(32));
        v.push(Instruction::I64ShrU);
        v.push(Instruction::LocalSet(klen_l));
        v.push(Instruction::LocalGet(k));
        v.extend(self.emit_untag());
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64ExtendI32U);
        v.push(Instruction::LocalSet(kptr_l));
        // hit = 0
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(hit_l));
        // cnt = mem64[CACHE_COUNT_ADDR]
        v.push(Instruction::I32Const(CACHE_COUNT_ADDR as i32));
        v.push(Instruction::I64Load(ma8.clone()));
        v.push(Instruction::LocalSet(cnt_l));
        // idx = 0
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(idx_l));
        // ── outer scan: Block A { Loop B { ... } } ──
        v.push(Instruction::Block(BlockType::Empty)); // A
        v.push(Instruction::Loop(BlockType::Empty)); // B
                                                     // if idx >= cnt → br A (exit scan)
        v.push(Instruction::LocalGet(idx_l));
        v.push(Instruction::LocalGet(cnt_l));
        v.push(Instruction::I64GeU);
        v.push(Instruction::BrIf(1));
        // slot = CACHE_SLOT_BASE + idx * CACHE_STRIDE
        v.push(Instruction::I64Const(CACHE_SLOT_BASE));
        v.push(Instruction::LocalGet(idx_l));
        v.push(Instruction::I64Const(CACHE_STRIDE));
        v.push(Instruction::I64Mul);
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(slot_l));
        // if mem64[slot+8] == klen:
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load(MemArg {
            offset: 8,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64Eq);
        v.push(Instruction::If(BlockType::Empty)); // C
                                                   //   eq = 1; j = 0
        v.push(Instruction::I64Const(1));
        v.push(Instruction::LocalSet(eq_l));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(j_l));
        //   Block D { Loop E { chunk compare } }
        v.push(Instruction::Block(BlockType::Empty)); // D
        v.push(Instruction::Loop(BlockType::Empty)); // E
                                                     //   if j >= klen>>3 → br D
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64Const(3));
        v.push(Instruction::I64ShrU);
        v.push(Instruction::I64GeU);
        v.push(Instruction::BrIf(1));
        //   if mem64[slot+24+j*8] != mem64[kptr+j*8] → eq = 0
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::I64Const(3));
        v.push(Instruction::I64Shl);
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load(MemArg {
            offset: 24,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalGet(kptr_l));
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::I64Const(3));
        v.push(Instruction::I64Shl);
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load(ma8.clone()));
        v.push(Instruction::I64Ne);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(eq_l));
        v.push(Instruction::End);
        //   if eq == 0 → br D (bail out of compare)
        v.push(Instruction::LocalGet(eq_l));
        v.push(Instruction::I64Eqz);
        v.push(Instruction::BrIf(1));
        //   j++; br E
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(j_l));
        v.push(Instruction::Br(0));
        v.push(Instruction::End); // E
        v.push(Instruction::End); // D
                                  //   tail = klen & -8 (low 3 bits cleared; NOT (klen>>3)<<3 — the
                                  //   peephole optimizer deletes const-3 shr/shl pairs as tag round-trips)
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64Const(-8));
        v.push(Instruction::I64And);
        v.push(Instruction::LocalSet(tail_l));
        //   Block G { Loop H { tail byte compare } }
        v.push(Instruction::Block(BlockType::Empty)); // G
        v.push(Instruction::Loop(BlockType::Empty)); // H
                                                     //   if tail >= klen → br G
        v.push(Instruction::LocalGet(tail_l));
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64GeU);
        v.push(Instruction::BrIf(1));
        //   if load8(slot+24+tail) != load8(kptr+tail) → eq = 0
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::LocalGet(tail_l));
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load8U(MemArg {
            offset: 24,
            align: 0,
            memory_index: 0,
        }));
        v.push(Instruction::LocalGet(kptr_l));
        v.push(Instruction::LocalGet(tail_l));
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load8U(ma0.clone()));
        v.push(Instruction::I64Ne);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(eq_l));
        v.push(Instruction::End);
        //   if eq == 0 → br G
        v.push(Instruction::LocalGet(eq_l));
        v.push(Instruction::I64Eqz);
        v.push(Instruction::BrIf(1));
        //   tail++; br H
        v.push(Instruction::LocalGet(tail_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(tail_l));
        v.push(Instruction::Br(0));
        v.push(Instruction::End); // H
        v.push(Instruction::End); // G
                                  //   if eq → res = mem64[slot+16]; hit = 1; br A (from J: 0=J,1=C,2=B,3=A)
        v.push(Instruction::LocalGet(eq_l));
        v.push(Instruction::I32WrapI64); // if consumes an i32 condition
        v.push(Instruction::If(BlockType::Empty)); // J
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load(MemArg {
            offset: 16,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalSet(res_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::LocalSet(hit_l));
        v.push(Instruction::Br(3));
        v.push(Instruction::End); // J
        v.push(Instruction::End); // C
                                  // idx++; br B
        v.push(Instruction::LocalGet(idx_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(idx_l));
        v.push(Instruction::Br(0));
        v.push(Instruction::End); // B
        v.push(Instruction::End); // A
        Ok(v)
    }

    /// Emit the cache insert for the key in local `k` (tagged Str) with the
    /// freshly-read tagged result in `res_l`. Count is in `cnt_l` (loaded by
    /// the lookup — still current: single-threaded, nothing appended since).
    /// Skips (falls through uncached) when the table is full or the key is
    /// longer than CACHE_KEY_CAP. Key bytes are COPIED into the slot (with
    /// the tail zeroed), so later mutation of the source buffer (TEMP_MEM
    /// reuse, heap aliasing) can never poison a cached entry.
    pub(crate) fn emit_storage_cache_insert(
        &mut self,
        _k: u32,
        res_l: u32,
        cnt_l: u32,
        slot_l: u32,
        j_l: u32,
        klen_l: u32,
        kptr_l: u32,
    ) -> Vec<Instruction<'static>> {
        let ma8 = MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        };
        let ma0 = MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        };
        let mut v = Vec::new();
        // guard: klen <= CAP && cnt < SLOTS
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64Const(CACHE_KEY_CAP));
        v.push(Instruction::I64LeU);
        v.push(Instruction::LocalGet(cnt_l));
        v.push(Instruction::I64Const(CACHE_SLOTS));
        v.push(Instruction::I64LtU);
        v.push(Instruction::I32And); // i64 comparisons return i32 — combine as i32
        v.push(Instruction::If(BlockType::Empty)); // L
                                                   // slot = SLOT_BASE + cnt*88
        v.push(Instruction::I64Const(CACHE_SLOT_BASE));
        v.push(Instruction::LocalGet(cnt_l));
        v.push(Instruction::I64Const(CACHE_STRIDE));
        v.push(Instruction::I64Mul);
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(slot_l));
        // mem64[slot+0] = kptr ; [slot+8] = klen ; [slot+16] = res
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(kptr_l));
        v.push(Instruction::I64Store(ma8.clone()));
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64Store(MemArg {
            offset: 8,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(res_l));
        v.push(Instruction::I64Store(MemArg {
            offset: 16,
            align: 3,
            memory_index: 0,
        }));
        // zero the 64-byte key-copy tail (8 × i64 store at +24..+88)
        for off in (24..88).step_by(8) {
            v.push(Instruction::LocalGet(slot_l));
            v.push(Instruction::I32WrapI64);
            v.push(Instruction::I64Const(0));
            v.push(Instruction::I64Store(MemArg {
                offset: off,
                align: 3,
                memory_index: 0,
            }));
        }
        // copy key bytes: j = 0; Block M { Loop N { if j>=klen br; slot[24+j] = key[j]; j++ } }
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(j_l));
        v.push(Instruction::Block(BlockType::Empty)); // M
        v.push(Instruction::Loop(BlockType::Empty)); // N
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::LocalGet(klen_l));
        v.push(Instruction::I64GeU);
        v.push(Instruction::BrIf(1));
        v.push(Instruction::LocalGet(slot_l));
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(kptr_l));
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I64Load8U(ma0.clone()));
        v.push(Instruction::I64Store8(MemArg {
            offset: 24,
            align: 0,
            memory_index: 0,
        }));
        v.push(Instruction::LocalGet(j_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(j_l));
        v.push(Instruction::Br(0));
        v.push(Instruction::End); // N
        v.push(Instruction::End); // M
                                  // count++
        v.push(Instruction::I32Const(CACHE_COUNT_ADDR as i32));
        v.push(Instruction::LocalGet(cnt_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::I64Store(ma8.clone()));
        v.push(Instruction::End); // L
        v
    }

    pub(crate) fn call_near_storage(
        &mut self,
        op: &str,
        a: &[LispVal],
    ) -> Result<Vec<Instruction<'static>>, String> {
        match op {
            // ═══════════════════════════════════════════════════════════════
            //  STRING-SAFE STORAGE FAMILY — near/storage_*
            //  Bytes-in-bytes-out over the raw NEAR host fns: strings are
            //  stored as their UTF-8 bytes (len from the register), so values
            //  survive fresh-memory transactions. The tagged-word API
            //  (near/store / near/load) keeps its 8-byte format for
            //  Num/Bool/Nil — do NOT mix families on the same key.
            //  Returns mirror the interpreter exactly: set→Num(0),
            //  get→Str ("" on miss), has→Num(1|0), remove→Num(0).
            // ═══════════════════════════════════════════════════════════════
            "near/storage_set" | "near/storage_write" => {
                if a.len() != 2 {
                    return Err("near/storage_set: need exactly 2 args (key, value)".into());
                }
                self.need_host(17);
                let key = self.expr(&a[0])?;
                let val = self.expr(&a[1])?;
                let k = self.local_idx("__sst_k");
                let val_l = self.local_idx("__sst_v");
                let mut v = Vec::new();
                v.extend(key);
                v.push(Instruction::LocalSet(k));
                // ── 2B binary-cell fast path (u128_storage.rs) ──
                // Literal key + limb-borne value ⇒ skip the to_str render:
                // store 0x00 || 16B LE, pass the packed tagged Str to the
                // generic write below. Dynamic keys and tagged values fall
                // through to the plain decimal path — byte-identical to
                // phase 1 (this is what keeps paid:/left: human-audit).
                if self.storage_reads_hot {
                    if let Some(binv) = self.try_hot_write(&a[0], &a[1])? {
                        v.extend(binv);
                        v.push(Instruction::LocalSet(val_l));
                        Self::emit_assert_tag_str(&mut v, k);
                        Self::emit_assert_tag_str(&mut v, val_l);
                        // ── P3 write-through: the 2B binary-cell write
                        // coalesces exactly like the generic one — upsert
                        // (k, val_l) and skip the immediate host write when
                        // the table took it; __h_wt_flush replays it once
                        // at the export boundary. ──
                        let (upsert, wt_flag) = self.emit_wt_upsert(k, val_l)?;
                        v.extend(upsert);
                        if wt_flag != u32::MAX {
                            v.push(Instruction::LocalGet(wt_flag));
                            v.push(Instruction::I64Eqz);
                            v.push(Instruction::If(BlockType::Empty));
                        }
                        // storage_write(klen, kptr, vlen, vptr, 0) — kptr is
                        // the LOW 32 bits of the payload (mask, never
                        // wrap(extend): that truncates the POINTER, not the
                        // length, and the flush replays garbage key bytes).
                        v.push(Instruction::LocalGet(k));
                        v.extend(self.emit_untag());
                        v.push(Instruction::I64Const(32));
                        v.push(Instruction::I64ShrU);
                        v.push(Instruction::LocalGet(k));
                        v.extend(self.emit_untag());
                        v.push(Instruction::I64Const(0xFFFF_FFFF));
                        v.push(Instruction::I64And);
                        v.push(Instruction::LocalGet(val_l));
                        v.extend(self.emit_untag());
                        v.push(Instruction::I64Const(32));
                        v.push(Instruction::I64ShrU);
                        v.push(Instruction::LocalGet(val_l));
                        v.extend(self.emit_untag());
                        v.push(Instruction::I64Const(0xFFFF_FFFF));
                        v.push(Instruction::I64And);
                        v.push(Instruction::I64Const(0));
                        v.push(Self::host_call(17));
                        v.push(Instruction::Drop);
                        if wt_flag != u32::MAX {
                            v.push(Instruction::End);
                        }
                        v.push(Instruction::I64Const(0));
                        v.extend(self.emit_tag_num());
                        return Ok(v);
                    }
                }
                v.extend(val);
                v.push(Instruction::LocalSet(val_l));
                // Runtime tag guard: both operands must be Str. A Num value
                // would untag to garbage ptr/len and silently write binary
                // junk — the erc20 hazard class. Trap instead (interp
                // hard-errors with the same rule).
                Self::emit_assert_tag_str(&mut v, k);
                Self::emit_assert_tag_str(&mut v, val_l);
                // ── P3 write-through: coalesce into the memo table with a
                // dirty bit; the immediate host write below is SKIPPED on the
                // upsert path (flag != u32::MAX ⇒ emitted) and replayed once
                // by __h_wt_flush at the export boundary. Fallback paths
                // (long key / full table) keep the immediate host write.
                let (upsert, wt_flag) = self.emit_wt_upsert(k, val_l)?;
                v.extend(upsert);
                if wt_flag != u32::MAX {
                    v.push(Instruction::LocalGet(wt_flag));
                    v.push(Instruction::I64Eqz);
                    v.push(Instruction::If(BlockType::Empty));
                }
                // storage_write(key_len, key_ptr, val_len, val_ptr, register=0)
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalGet(val_l));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(val_l));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(17));
                v.push(Instruction::Drop); // evicted-length return is not the Lisp result
                if wt_flag != u32::MAX {
                    v.push(Instruction::End);
                }
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "near/storage_get" | "near/storage_read" => {
                if a.len() != 1 {
                    return Err("near/storage_get: need exactly 1 arg (key)".into());
                }
                self.need_host(18);
                self.need_host(1);
                self.need_host(0);
                let key = self.expr(&a[0])?;
                let k = self.local_idx("__sg_k");
                let len_l = self.local_idx("__sg_len");
                let dst_l = self.local_idx("__sg_dst");
                let tmp_l = self.local_idx("__sg_tmp");
                let new_l = self.local_idx("__sg_new");
                // storage-read memo cache locals
                let res_l = self.local_idx("__sg_res");
                let hit_l = self.local_idx("__sg_hit");
                let cnt_l = self.local_idx("__sg_cnt");
                let idx_l = self.local_idx("__sg_idx");
                let slot_l = self.local_idx("__sg_slot");
                let j_l = self.local_idx("__sg_j");
                let eq_l = self.local_idx("__sg_eq");
                let klen_l = self.local_idx("__sg_klen");
                let kptr_l = self.local_idx("__sg_kptr");
                let tail_l = self.local_idx("__sg_tail");
                let ma8 = MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                let mem_limit = (self.memory_pages as i64) * 65536;
                let mut v = Vec::new();
                v.extend(key);
                v.push(Instruction::LocalSet(k));
                Self::emit_assert_tag_str(&mut v, k);
                // ── memo cache lookup (per-tx storage-read cache) ──
                v.extend(self.emit_storage_cache_lookup(
                    k, res_l, hit_l, cnt_l, idx_l, slot_l, j_l, eq_l, klen_l, kptr_l, tail_l,
                )?);
                // ── miss → host read path, then insert into the cache ──
                v.push(Instruction::LocalGet(hit_l));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(BlockType::Empty));
                // storage_read(key_len, key_ptr, register=0) → success flag
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(18));
                // if flag == 0 → miss → Nil (typed (opt str): `??`/default handles
                // the miss; returning Str("") made fallbacks unreachable — FT bug)
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(TAG_NIL));
                v.push(Instruction::Else);
                // len = register_len(0)
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1));
                v.push(Instruction::LocalSet(len_l));
                // bump-allocate len bytes (8-aligned) from RUNTIME_HEAP_PTR (addr 56)
                v.push(Instruction::I64Const(56));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64Load(ma8.clone()));
                v.push(Instruction::LocalSet(tmp_l));
                v.push(Instruction::LocalGet(tmp_l));
                v.push(Instruction::LocalGet(len_l));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Const(7));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Const(-8));
                v.push(Instruction::I64And);
                v.push(Instruction::LocalSet(new_l));
                v.push(Instruction::LocalGet(new_l));
                v.push(Instruction::I64Const(mem_limit));
                v.push(Instruction::I64LtU);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::I64Const(56));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalGet(new_l));
                v.push(Instruction::I64Store(ma8.clone()));
                v.push(Instruction::Else);
                v.push(Instruction::Unreachable); // out of memory — hard error
                v.push(Instruction::End);
                v.push(Instruction::LocalGet(tmp_l));
                v.push(Instruction::LocalSet(dst_l));
                // read_register(0, dst) — copies the value bytes (ptr is u64 in the host ABI)
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(dst_l));
                v.push(Self::host_call(0));
                // packed = dst | len<<32, then tag as Str
                v.push(Instruction::LocalGet(len_l));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(dst_l));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                // save result, then insert into the cache (skips when full /
                // key > 64 bytes — uncached fallback)
                v.push(Instruction::LocalSet(res_l));
                v.extend(
                    self.emit_storage_cache_insert(k, res_l, cnt_l, slot_l, j_l, klen_l, kptr_l),
                );
                v.push(Instruction::End);
                // 2B string-context normalization: any storage_get can
                // return a binary cell (0x00 || 16B LE) — the write-side
                // splice makes them reachable under ANY key spelling.
                // String sinks (log / str-cat / return / decimal parse)
                // need canonical decimal. Sniff: Str-tag + non-empty +
                // NUL first byte ⇒ render limbs via __h_u128_to_str
                // (identical text to the tagged path); anything else ⇒
                // pass through untouched.
                // Placed AFTER the cache insert so hit and miss normalize
                // alike and the cache itself stays raw. Limb-context callers
                // (emit_u128_val sniff) consume the raw cell directly and
                // never reach this arm twice.
                if self.storage_reads_hot && !self.b2b_limb_read_active {
                    // 2B-fixed: normalize at EVERY storage_get site whose
                    // value can reach a string sink — dynamic keys included.
                    // The write-side splice makes binary cells reachable
                    // under any key spelling (computed keys that alias a
                    // literal-written cell), so a literal-key-only guard
                    // leaks raw 17-byte cells into __h_u128_parse
                    // (pool_internal quote_buy trap). NIL-miss guard keeps
                    // misses untouched; len>0 keeps byte-exact empty values
                    // (decimal "" and binary cells are never confusable).
                    {
                        let h = self.ensure_u128_str_helpers();
                        let ptr_l = self.local_idx("__b2b_norm_ptr");
                        let len_l = self.local_idx("__b2b_norm_len");
                        // NIL-miss guard: only Str-tagged results are
                        // normalized. A miss returns TAG_NIL — untagging it
                        // yields ptr 0 and load8(addr 0) would misread heap
                        // zero-page as a binary cell ("0" on miss, breaking
                        // `default`/nil string sinks). Non-Str ⇒ pass through.
                        v.push(Instruction::LocalGet(res_l));
                        v.push(Instruction::I64Const(7));
                        v.push(Instruction::I64And);
                        v.push(Instruction::I64Const(TAG_STR));
                        v.push(Instruction::I64Eq);
                        v.push(Instruction::If(BlockType::Empty));
                        v.push(Instruction::LocalGet(res_l));
                        v.extend(self.emit_untag());
                        v.push(Instruction::I64Const(0xFFFF_FFFF));
                        v.push(Instruction::I64And);
                        v.push(Instruction::LocalSet(ptr_l));
                        v.push(Instruction::LocalGet(ptr_l));
                        v.push(Instruction::I32WrapI64);
                        v.push(Instruction::I64Load8U(wasm_encoder::MemArg {
                            offset: 0,
                            align: 0,
                            memory_index: 0,
                        }));
                        // First byte as condition — but we need INVERTED
                        // polarity (normalize when byte == 0), so route the
                        // byte through Eqz FIRST, then If on the result.
                        v.push(Instruction::I64Eqz);
                        v.push(Instruction::If(BlockType::Empty));
                        // Second tier: a zero-LENGTH Str ("") is never a
                        // binary cell (cells are 17 bytes) — skip so
                        // byte-exact empty values stay empty. Non-empty +
                        // NUL first byte is the binary-cell shape.
                        v.push(Instruction::LocalGet(res_l));
                        v.extend(self.emit_untag());
                        v.push(Instruction::I64Const(32));
                        v.push(Instruction::I64ShrU);
                        v.push(Instruction::I64Eqz);
                        v.push(Instruction::If(BlockType::Empty));
                        v.push(Instruction::Else);
                        // NUL + non-empty ⇒ binary cell: render the PAYLOAD
                        // (ptr+1 skips the 0x00 tag byte — cells are
                        // 0x00 || 16B LE; rendering at ptr would fold the
                        // tag into the value, 1000 → 256000).
                        v.push(Instruction::LocalGet(ptr_l));
                        v.push(Instruction::I64Const(1));
                        v.push(Instruction::I64Add);
                        v.push(Self::call_user(h.to_str));
                        v.push(Instruction::LocalSet(res_l));
                        v.push(Instruction::End);
                        v.push(Instruction::End);
                        v.push(Instruction::End); // close the Str-tag guard
                    }
                }
                v.push(Instruction::LocalGet(res_l));
                Ok(v)
            }
            "near/storage_has" | "near/storage_has_key" => {
                if a.len() != 1 {
                    return Err("near/storage_has: need exactly 1 arg (key)".into());
                }
                let key = self.expr(&a[0])?;
                let k = self.local_idx("__ssh_k");
                let mut v = Vec::new();
                self.need_host(20); // storage_has_key
                v.extend(key);
                v.push(Instruction::LocalSet(k));
                Self::emit_assert_tag_str(&mut v, k);
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Self::host_call(20));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64And);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "near/storage_remove" => {
                if a.len() != 1 {
                    return Err("near/storage_remove: need exactly 1 arg (key)".into());
                }
                let key = self.expr(&a[0])?;
                let k = self.local_idx("__ssr_k");
                let mut v = Vec::new();
                self.need_host(19); // storage_remove — host_call(19) below needs the import registered
                v.extend(key);
                v.push(Instruction::LocalSet(k));
                Self::emit_assert_tag_str(&mut v, k);
                // P3: replay any pending coalesced writes FIRST (program
                // order), then remove from real storage, then drop the memo
                // table (count=0 — a later re-put upserts a fresh slot).
                v.extend(self.emit_wt_flush_call());
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(k));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(19));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                Ok(v)
            }

            "near/store" => {
                let key = self.expr(&a[0])?;
                let val = self.expr(&a[1])?;
                let __s = self.local_idx("__s");
                let __v = self.local_idx("__sv");
                let mut v = Vec::new();
                v.extend(key);
                v.push(Instruction::LocalSet(__s));
                v.extend(val);
                v.push(Instruction::LocalSet(__v));
                let ma = MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::LocalGet(__v));
                v.push(Instruction::I64Store(ma));
                // storage_write(key_len, key_ptr, val_len=8, val_ptr=STORAGE_BUF, register=0)
                v.push(Instruction::LocalGet(__s));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(__s));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::I64Const(8));
                v.push(Instruction::I64Const(STORAGE_BUF));
                v.push(Instruction::I64Const(0));
                self.need_host(17);
                v.push(Self::host_call(17));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "near/load" => {
                let key_expr = self.expr(&a[0])?;
                let key_local = self.local_idx("__load_key");
                let mut v = Vec::new();
                v.extend(key_expr);
                v.push(Instruction::LocalSet(key_local));
                v.push(Instruction::LocalGet(key_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(key_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::I64Const(1));
                self.need_host(18);
                v.push(Self::host_call(18));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(STORAGE_BUF));
                self.need_host(0);
                v.push(Self::host_call(0));
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::I64Load(MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::End);
                Ok(v)
            }
            "near/remove" => {
                let key = self.expr(&a[0])?;
                let __s = self.local_idx("__s");
                let mut v = Vec::new();
                v.extend(key);
                v.push(Instruction::LocalSet(__s));
                v.push(Instruction::LocalGet(__s));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(__s));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::I64Const(0));
                self.need_host(19);
                v.push(Self::host_call(19));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
                        "near/store_num" => {
                // Numeric storage key: the checker types the key as int and
                // the interpreter namespaces it as the decimal string
                // (key_of → to_string). The wasm side serializes the same
                // decimal bytes into the 4184-downward scratch (log_num's
                // layout) and passes (len, ptr) to storage_write.
                // (2026-10-09: clmm differential caught the old emission
                // treating the tagged num as a packed string → key_len 0.)
                let key = self.expr(&a[0])?;
                let val = self.expr(&a[1])?;
                let __s = self.local_idx("__s");
                let __n = self.local_idx("__n");
                let nk_ptr = self.local_idx("__nk_ptr");
                let nk_len = self.local_idx("__nk_len");
                let mut v = Vec::new();
                v.extend(key);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(__s));
                v.extend(val);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(__n));
                v.extend(self.emit_num_key_decimal(__s));
                let ma = MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::LocalGet(__n));
                v.push(Instruction::I64Store(ma));
                // storage_write(key_len, key_ptr, value_len=8, value_ptr, 0)
                v.push(Instruction::LocalGet(nk_len));
                v.push(Instruction::LocalGet(nk_ptr));
                v.push(Instruction::I64Const(8));
                v.push(Instruction::I64Const(STORAGE_BUF));
                v.push(Instruction::I64Const(0));
                self.need_host(17);
                v.push(Self::host_call(17));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "near/load_num" => {
                let key_expr = self.expr(&a[0])?;
                let key_local = self.local_idx("__ln_key");
                let nk_ptr = self.local_idx("__nk_ptr");
                let nk_len = self.local_idx("__nk_len");
                let mut v = Vec::new();
                v.extend(key_expr);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(key_local));
                v.extend(self.emit_num_key_decimal(key_local));
                // storage_read(key_len, key_ptr, 0)
                v.push(Instruction::LocalGet(nk_len));
                v.push(Instruction::LocalGet(nk_ptr));
                v.push(Instruction::I64Const(0));
                self.need_host(18);
                v.push(Self::host_call(18));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Const(STORAGE_BUF));
                self.need_host(0);
                v.push(Self::host_call(0));
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::I64Load(MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                // tag the hit path — parity with the miss branch (tagged 0)
                // and the language's tagged-num convention (2026-10-09:
                // clmm differential caught the asymmetry).
                v.extend(self.emit_tag_num());
                v.push(Instruction::End);
                Ok(v)
            }
"near/has_key" => {
                let key = self.expr(&a[0])?;
                let __s = self.local_idx("__s");
                let mut v = Vec::new();
                v.extend(key);
                v.push(Instruction::LocalSet(__s));
                v.push(Instruction::LocalGet(__s));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(__s));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                self.need_host(20);
                v.push(Self::host_call(20));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64And);
                v.extend(self.emit_tag_num());
                Ok(v)
            }

            // ── near/kv: composite key-value store ──
            // (near/kv "prefix" part1 part2 ... val)
            // Last arg = value (i64), all preceding = key parts (strings).
            // Builds composite key in KEY_BUF via byte-copy loop, then storage_write.
            "near/kv" => {
                self.need_host(17);
                let n_parts = a.len().saturating_sub(1);
                if n_parts < 1 {
                    return Err("near/kv needs >= 2 args: key parts + value".into());
                }
                let val_expr = self.expr(&a[a.len() - 1])?;
                let ma8 = MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                let ma0 = MemArg {
                    offset: 0,
                    align: 0,
                    memory_index: 0,
                };
                let mut v = Vec::new();
                let off = self.local_idx("__kv_off");
                let part = self.local_idx("__kv_part");
                let raw = self.local_idx("__kv_raw");
                let plen = self.local_idx("__kv_plen");
                let pptr = self.local_idx("__kv_pptr");
                let ci = self.local_idx("__kv_ci");
                // Evaluate value first, save to local
                v.extend(val_expr);
                let val_local = self.local_idx("__kv_val");
                v.push(Instruction::LocalSet(val_local));
                // Money-safety guard: near/kv persists an 8-byte TAGGED i64.
                // A string value would write a dangling (tag,len,ptr) cell that
                // reads back as zeros in every LATER execution (same-execution
                // reads resolve via the heap). Trap loudly instead of silently
                // corrupting wallet state — string values must use
                // near/storage-set / near/storage-get.
                v.push(Instruction::LocalGet(val_local));
                v.push(Instruction::I64Const(7)); // tag = low 3 bits
                v.push(Instruction::I64And);
                v.push(Instruction::I64Const(TAG_NUM as i64)); // int-only
                v.push(Instruction::I64Ne);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::Unreachable);
                v.push(Instruction::End);
                // offset = 0
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalSet(off));
                // Pre-evaluate all part expressions
                let mut part_exprs = Vec::new();
                for i in 0..n_parts {
                    part_exprs.push(self.expr(&a[i])?);
                }
                // For each part: untag, extract ptr/len, byte-copy to KEY_BUF, advance offset
                for part_e in part_exprs {
                    v.extend(part_e);
                    v.push(Instruction::LocalSet(part));
                    // Untag → raw = (len << 32) | ptr
                    v.push(Instruction::LocalGet(part));
                    v.extend(self.emit_untag());
                    v.push(Instruction::LocalSet(raw));
                    // plen = raw >> 32
                    v.push(Instruction::LocalGet(raw));
                    v.push(Instruction::I64Const(32));
                    v.push(Instruction::I64ShrU);
                    v.push(Instruction::LocalSet(plen));
                    // pptr = raw & 0xFFFFFFFF
                    v.push(Instruction::LocalGet(raw));
                    v.push(Instruction::I32WrapI64);
                    v.push(Instruction::I64ExtendI32U);
                    v.push(Instruction::LocalSet(pptr));
                    // ci = 0
                    v.push(Instruction::I64Const(0));
                    v.push(Instruction::LocalSet(ci));
                    // byte-copy loop: while ci < plen { KEY_BUF[off+ci] = mem[pptr+ci]; ci++ }
                    v.push(Instruction::Block(BlockType::Empty));
                    v.push(Instruction::Loop(BlockType::Empty));
                    // if ci >= plen: break
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::LocalGet(plen));
                    v.push(Instruction::I64GeU);
                    v.push(Instruction::BrIf(1));
                    // dst = KEY_BUF + off + ci (i32)
                    v.push(Instruction::I64Const(KEY_BUF));
                    v.push(Instruction::LocalGet(off));
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I32WrapI64);
                    // src = pptr + ci (i32)
                    v.push(Instruction::LocalGet(pptr));
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I32WrapI64);
                    // load 1 byte from src (zero-extend to i64), store 8 bytes to dst
                    v.push(Instruction::I64Load8U(ma0.clone()));
                    v.push(Instruction::I64Store(ma0.clone()));
                    // ci++
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::I64Const(1));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::LocalSet(ci));
                    v.push(Instruction::Br(0));
                    v.push(Instruction::End); // loop
                    v.push(Instruction::End); // block
                                              // off += plen
                    v.push(Instruction::LocalGet(off));
                    v.push(Instruction::LocalGet(plen));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::LocalSet(off));
                }
                // Write tagged value to STORAGE_BUF
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::LocalGet(val_local));
                v.push(Instruction::I64Store(ma8));
                // storage_write(key_len=off, key_ptr=KEY_BUF, val_len=8, val_ptr=STORAGE_BUF, register=0)
                v.push(Instruction::LocalGet(off));
                v.push(Instruction::I64Const(KEY_BUF));
                v.push(Instruction::I64Const(8));
                v.push(Instruction::I64Const(STORAGE_BUF));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(17));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }

            // ── near/kv-get: read from composite key ──
            // (near/kv-get "prefix" part1 part2 ...)
            // All args are key parts (strings). Returns tagged value or 0.
            "near/kv-get" => {
                self.need_host(18);
                self.need_host(0);
                let n_parts = a.len();
                if n_parts < 1 {
                    return Err("near/kv-get needs >= 1 key part".into());
                }
                let ma8 = MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                let ma0 = MemArg {
                    offset: 0,
                    align: 0,
                    memory_index: 0,
                };
                let mut v = Vec::new();
                let off = self.local_idx("__kvg_off");
                let part = self.local_idx("__kvg_part");
                let raw = self.local_idx("__kvg_raw");
                let plen = self.local_idx("__kvg_plen");
                let pptr = self.local_idx("__kvg_pptr");
                let ci = self.local_idx("__kvg_ci");
                // offset = 0
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalSet(off));
                // Pre-evaluate all part expressions
                let mut part_exprs = Vec::new();
                for i in 0..n_parts {
                    part_exprs.push(self.expr(&a[i])?);
                }
                // Build composite key in KEY_BUF
                for part_e in part_exprs {
                    v.extend(part_e);
                    v.push(Instruction::LocalSet(part));
                    // Untag → raw = (len << 32) | ptr
                    v.push(Instruction::LocalGet(part));
                    v.extend(self.emit_untag());
                    v.push(Instruction::LocalSet(raw));
                    // plen = raw >> 32
                    v.push(Instruction::LocalGet(raw));
                    v.push(Instruction::I64Const(32));
                    v.push(Instruction::I64ShrU);
                    v.push(Instruction::LocalSet(plen));
                    // pptr = raw & 0xFFFFFFFF
                    v.push(Instruction::LocalGet(raw));
                    v.push(Instruction::I32WrapI64);
                    v.push(Instruction::I64ExtendI32U);
                    v.push(Instruction::LocalSet(pptr));
                    // ci = 0
                    v.push(Instruction::I64Const(0));
                    v.push(Instruction::LocalSet(ci));
                    // byte-copy loop
                    v.push(Instruction::Block(BlockType::Empty));
                    v.push(Instruction::Loop(BlockType::Empty));
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::LocalGet(plen));
                    v.push(Instruction::I64GeU);
                    v.push(Instruction::BrIf(1));
                    v.push(Instruction::I64Const(KEY_BUF));
                    v.push(Instruction::LocalGet(off));
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I32WrapI64);
                    v.push(Instruction::LocalGet(pptr));
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::I32WrapI64);
                    v.push(Instruction::I64Load8U(ma0.clone()));
                    v.push(Instruction::I64Store(ma0.clone()));
                    v.push(Instruction::LocalGet(ci));
                    v.push(Instruction::I64Const(1));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::LocalSet(ci));
                    v.push(Instruction::Br(0));
                    v.push(Instruction::End);
                    v.push(Instruction::End);
                    v.push(Instruction::LocalGet(off));
                    v.push(Instruction::LocalGet(plen));
                    v.push(Instruction::I64Add);
                    v.push(Instruction::LocalSet(off));
                }
                // storage_read(key_len=off, key_ptr=KEY_BUF, register=1)
                v.push(Instruction::LocalGet(off));
                v.push(Instruction::I64Const(KEY_BUF));
                v.push(Instruction::I64Const(1));
                v.push(Self::host_call(18));
                // 0 = not found
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                v.push(Instruction::Else);
                // register_read(1, STORAGE_BUF) — void
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(STORAGE_BUF));
                v.push(Self::host_call(0));
                // Load tagged value from STORAGE_BUF
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::I64Load(ma8));
                v.push(Instruction::End);
                Ok(v)
            }
            "near/storage_usage" => {
                self.need_host(11);
                let mut v = vec![Self::host_call(11)];
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            // near/kstore: (near/kstore prefix account val) — FP_GLOBAL-safe storage via KEY_BUF
            // Concatenates prefix + account as key, stores value (tagged i64).
            "near/kstore" => {
                if a.len() != 3 {
                    return Err("near/kstore requires 3 args: prefix account value".into());
                }
                self.need_host(17);
                self.need_host(0);
                self.need_host(1);
                let prefix_expr = self.expr(&a[0])?;
                let acct_expr = self.expr(&a[1])?;
                let val_expr = self.expr(&a[2])?;
                let prefix_local = self.local_idx("__kstore_prefix");
                let acct_local = self.local_idx("__kstore_acct");
                let key_len_local = self.local_idx_i32("__kstore_keylen");
                let ma = wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                let mut v = Vec::new();
                // Evaluate prefix, account, value and save to locals
                v.extend(prefix_expr);
                v.push(Instruction::LocalSet(prefix_local));
                v.extend(acct_expr);
                v.push(Instruction::LocalSet(acct_local));
                // Store tagged val at STORAGE_BUF
                // I64Store: [addr (i32), value (i64)] - push addr FIRST, then value
                v.push(Instruction::I32Const(STORAGE_BUF as i32)); // addr (i32) - pushed FIRST
                v.extend(val_expr); // value (i64) - pushed SECOND
                v.push(Instruction::I64Store(ma));

                // Copy prefix to KEY_BUF
                // MemoryCopy: dst (i32), src (i32), len (i32)
                v.push(Instruction::I32Const(KEY_BUF as i32)); // dst
                v.push(Instruction::LocalGet(prefix_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64); // src = prefix ptr
                v.push(Instruction::LocalGet(prefix_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // prefix_len (i64)
                v.push(Instruction::I32WrapI64); // len = prefix_len (i32)
                v.push(Instruction::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });

                // key_len = prefix_len (save for later)
                v.push(Instruction::LocalGet(prefix_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::LocalSet(key_len_local));

                // Copy account to KEY_BUF + prefix_len
                v.push(Instruction::I32Const(KEY_BUF as i32));
                v.push(Instruction::LocalGet(key_len_local));
                v.push(Instruction::I32Add); // dst = KEY_BUF + prefix_len
                v.push(Instruction::LocalGet(acct_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64); // src = account ptr
                v.push(Instruction::LocalGet(acct_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // account_len (i64)
                v.push(Instruction::I32WrapI64); // len = account_len (i32)
                v.push(Instruction::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });

                // key_len = prefix_len + account_len
                v.push(Instruction::LocalGet(key_len_local));
                v.push(Instruction::LocalGet(acct_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Add);
                v.push(Instruction::LocalSet(key_len_local));

                // storage_write(key_len, KEY_BUF, val_len=8, STORAGE_BUF, register=0)
                v.push(Instruction::LocalGet(key_len_local));
                v.extend(self.emit_i32_to_i64());
                v.push(Instruction::I64Const(KEY_BUF as i64));
                v.push(Instruction::I64Const(8));
                v.push(Instruction::I64Const(STORAGE_BUF));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(17));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            // near/kload: (near/kload prefix account) — FP_GLOBAL-safe storage load
            // Returns tagged value or 0 (tagged as Num) if not found.
            "near/kload" => {
                if a.len() != 2 {
                    return Err("near/kload requires 2 args: prefix account".into());
                }
                let prefix_expr = self.expr(&a[0])?;
                let acct_expr = self.expr(&a[1])?;
                let prefix_local = self.local_idx("__kload_prefix");
                let acct_local = self.local_idx("__kload_acct");
                let key_len_local = self.local_idx_i32("__kload_keylen");
                let ma = wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                };
                let mut v = Vec::new();
                // Evaluate prefix and account, save to locals
                v.extend(prefix_expr);
                v.push(Instruction::LocalSet(prefix_local));
                v.extend(acct_expr);
                v.push(Instruction::LocalSet(acct_local));

                // Copy prefix to KEY_BUF
                // MemoryCopy: dst (i32), src (i32), len (i32)
                v.push(Instruction::I32Const(KEY_BUF as i32)); // dst
                v.push(Instruction::LocalGet(prefix_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64); // src = prefix ptr
                v.push(Instruction::LocalGet(prefix_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // prefix_len (i64)
                v.push(Instruction::I32WrapI64); // len = prefix_len (i32)
                v.push(Instruction::LocalTee(key_len_local)); // save for later AND keep on stack
                v.push(Instruction::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });

                // Copy account to KEY_BUF + prefix_len
                v.push(Instruction::I32Const(KEY_BUF as i32));
                v.push(Instruction::LocalGet(key_len_local));
                v.push(Instruction::I32Add); // dst = KEY_BUF + prefix_len
                v.push(Instruction::LocalGet(acct_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64); // src = account ptr
                v.push(Instruction::LocalGet(acct_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // account_len (i64)
                v.push(Instruction::I32WrapI64); // len = account_len (i32)
                v.push(Instruction::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });

                // Compute total key_len = prefix_len + account_len
                v.push(Instruction::LocalGet(key_len_local)); // prefix_len (i32)
                v.push(Instruction::LocalGet(acct_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // account_len (i64)
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I32Add);
                v.push(Instruction::LocalSet(key_len_local)); // key_len = prefix_len + account_len

                // storage_read(key_len, KEY_BUF, register=1) → returns 0 if not found, 1 if found
                v.push(Instruction::LocalGet(key_len_local));
                v.extend(self.emit_i32_to_i64()); // host expects i64
                v.push(Instruction::I64Const(KEY_BUF as i64));
                v.push(Instruction::I64Const(1)); // register 1
                self.need_host(18);
                v.push(Self::host_call(18)); // storage_read

                // Check return value: 0 = not found, 1 = found
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                // Not found: return tagged 0
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                v.push(Instruction::Else);
                // Found: read_register(1, STORAGE_BUF)
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(STORAGE_BUF));
                self.need_host(0);
                v.push(Self::host_call(0)); // read_register
                v.push(Instruction::I32Const(STORAGE_BUF as i32));
                v.push(Instruction::I64Load(ma));
                v.extend(self.emit_tag_validate());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/store-deposit" => {
                // (near/store-deposit key) — stores attached_deposit (u128, 16 bytes)
                // directly from TEMP_MEM under the given storage key.
                // attached_deposit writes 16 bytes to TEMP_MEM (host idx 14).
                self.need_host(14); // attached_deposit
                self.need_host(17); // storage_write
                let key_expr = self.expr(&a[0])?;
                let key_local = self.local_idx("__sd_key");
                let mut v = Vec::new();
                // Call attached_deposit(TEMP_MEM) → writes 16 bytes at TEMP_MEM (addr 64).
                v.push(Instruction::I64Const(TEMP_MEM as i64));
                v.push(Self::host_call(14));
                // Save key for reuse.
                v.extend(key_expr);
                v.push(Instruction::LocalSet(key_local));
                // storage_write(key_len, key_ptr, val_len=16, val_ptr=TEMP_MEM, register_id=0)
                v.push(Instruction::LocalGet(key_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // key_len
                v.push(Instruction::LocalGet(key_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // key_ptr
                v.push(Instruction::I64Const(16)); // val_len
                v.push(Instruction::I64Const(TEMP_MEM)); // val_ptr
                v.push(Instruction::I64Const(0)); // register_id
                v.push(Self::host_call(17));
                v.push(Instruction::Drop);
                v.push(Instruction::I64Const(TAG_NIL));
                Ok(v)
            }
            "near/load-amount" => {
                // (near/load-amount key) — reads 16-byte u128 from storage into TEMP_MEM
                // and returns a tagged string (len=16 | ptr=TEMP_MEM) so it can be passed
                // to near/batch-transfer. Returns nil if the key is not found.
                self.need_host(18); // storage_read
                self.need_host(0); // read_register
                let key_expr = self.expr(&a[0])?;
                let key_local = self.local_idx("__la_key");
                let mut v = Vec::new();
                v.extend(key_expr);
                v.push(Instruction::LocalSet(key_local));
                // storage_read(key_len, key_ptr, register_id=1)
                v.push(Instruction::LocalGet(key_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // key_len
                v.push(Instruction::LocalGet(key_local));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // key_ptr
                v.push(Instruction::I64Const(1)); // register 1
                v.push(Self::host_call(18));
                // Check return: 0 = not found, 1 = found
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Eq);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                // Not found: return nil
                v.push(Instruction::I64Const(TAG_NIL));
                v.push(Instruction::Else);
                // Found: read_register(1, TEMP_MEM) → writes 16 bytes at TEMP_MEM
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(TEMP_MEM));
                v.push(Self::host_call(0));
                // Return tagged string: (16 << 32) | TEMP_MEM
                v.push(Instruction::I64Const(16));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::I64Const(TEMP_MEM));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            // ═══════════════════════════════════════════════════════════════
            //  STORAGE ITERATION — host fns 36 / 38
            //  storage_iter_prefix(len, ptr) → u64 iterator id;
            //  storage_iter_next(id, key_reg=1, val_reg=2) → 1|0.
            //  Interp twin: bytecode near/storage_iter_* — sorted snapshot,
            //  skip-deleted. Read-only for contract storage, so the
            //  storage-read memo cache stays valid (no flush needed).
            // ═══════════════════════════════════════════════════════════════
            "near/storage_iter_prefix" | "storage-iter-prefix" | "storage_iter_prefix" => {
                if a.len() != 1 {
                    return Err("near/storage_iter_prefix: need exactly 1 arg (prefix)".into());
                }
                self.need_host(36); // storage_iter_prefix
                let p = self.expr(&a[0])?;
                let p_l = self.local_idx("__sip_p");
                let mut v = Vec::new();
                v.extend(p);
                v.push(Instruction::LocalSet(p_l));
                // Runtime tag guard: prefix must be Str (same rule as the
                // storage_set/get/has/remove arms — the erc20 hazard class).
                Self::emit_assert_tag_str(&mut v, p_l);
                // storage_iter_prefix(prefix_len, prefix_ptr) → iterator id
                v.push(Instruction::LocalGet(p_l));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalGet(p_l));
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Self::host_call(36));
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "near/storage_iter_next" | "storage-iter-next" | "storage_iter_next" => {
                if a.len() != 1 {
                    return Err("near/storage_iter_next: need exactly 1 arg (iterator id)".into());
                }
                self.need_host(38); // storage_iter_next
                self.need_host(1); // register_len
                self.need_host(0); // read_register
                let id = self.expr(&a[0])?;
                let id_l = self.local_idx("__sin_id");
                let len_l = self.local_idx("__sin_len");
                let buf_l = self.local_idx("__sin_buf");
                let mut v = Vec::new();
                v.extend(id);
                v.push(Instruction::LocalSet(id_l));
                // storage_iter_next(id, key_register=1, value_register=2) → 1|0
                v.push(Instruction::LocalGet(id_l));
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(1));
                v.push(Instruction::I64Const(2));
                v.push(Self::host_call(38));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(BlockType::Result(ValType::I64)));
                v.push(Instruction::I64Const(TAG_NIL)); // exhausted
                v.push(Instruction::Else);
                // len = register_len(1)
                v.push(Instruction::I64Const(1));
                v.push(Self::host_call(1));
                v.push(Instruction::LocalSet(len_l));
                // bump-allocate len bytes (8-aligned) from RUNTIME_HEAP_PTR —
                // the near/storage_read miss-path pattern (addr 56)
                v.extend(self.emit_rtheap_alloc(buf_l, len_l));
                // read_register(1, buf) — the key bytes
                v.push(Instruction::I64Const(1));
                v.push(Instruction::LocalGet(buf_l));
                v.push(Self::host_call(0));
                // packed = buf | len<<32, tagged Str
                v.push(Instruction::LocalGet(len_l));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(buf_l));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            _ => Err("__not_handled__".into()),
        }
    }

    /// Convert an UNTAGGED i64 key (already in local `src`) into decimal
    /// bytes in the 4184-downward scratch (log_num's digit layout, with
    /// '-' sign for negatives and the '0' special case). Leaves results
    /// in locals `__nk_ptr` / `__nk_len` (no stack effect).
    fn emit_num_key_decimal(&mut self, src: u32) -> Vec<Instruction<'static>> {
        let v_i = self.local_idx("__nk_v");
        let neg = self.local_idx("__nk_neg");
        let d = self.local_idx("__nk_d");
        let ptr_l = self.local_idx("__nk_ptr");
        let len_l = self.local_idx("__nk_len");
        let mut v = Vec::new();
        v.push(Instruction::LocalGet(src));
        v.push(Instruction::LocalSet(v_i));
        // neg = (v < 0) as u64
        v.push(Instruction::LocalGet(v_i));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::I64LtS);
        v.push(Instruction::I64ExtendI32U);
        v.push(Instruction::LocalSet(neg));
        // v = neg ? (0 - v) : v
        v.push(Instruction::LocalGet(neg));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::If(BlockType::Result(ValType::I64)));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalGet(v_i));
        v.push(Instruction::I64Sub);
        v.push(Instruction::Else);
        v.push(Instruction::LocalGet(v_i));
        v.push(Instruction::End);
        v.push(Instruction::LocalSet(v_i));
        // ptr = 4184, len = 0
        v.push(Instruction::I64Const(4184));
        v.push(Instruction::LocalSet(ptr_l));
        v.push(Instruction::I64Const(0));
        v.push(Instruction::LocalSet(len_l));
        // loop: while v != 0
        v.push(Instruction::Block(BlockType::Empty));
        v.push(Instruction::Loop(BlockType::Empty));
        v.push(Instruction::LocalGet(v_i));
        v.push(Instruction::I64Eqz);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::Br(2));
        v.push(Instruction::End);
        v.push(Instruction::LocalGet(v_i));
        v.push(Instruction::I64Const(10));
        v.push(Instruction::I64RemS);
        v.push(Instruction::LocalSet(d));
        v.push(Instruction::LocalGet(v_i));
        v.push(Instruction::I64Const(10));
        v.push(Instruction::I64DivS);
        v.push(Instruction::LocalSet(v_i));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Sub);
        v.push(Instruction::LocalSet(ptr_l));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::LocalGet(d));
        v.push(Instruction::I64Const(48));
        v.push(Instruction::I64Add);
        v.push(Instruction::I32WrapI64);
        v.extend(self.emit_safe_store8());
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(len_l));
        v.push(Instruction::Br(0));
        v.push(Instruction::End);
        v.push(Instruction::End);
        // zero special case
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I64Eqz);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::I64Const(4183));
        v.push(Instruction::LocalSet(ptr_l));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I64Const(48));
        v.push(Instruction::I32WrapI64);
        v.extend(self.emit_safe_store8());
        v.push(Instruction::I64Const(1));
        v.push(Instruction::LocalSet(len_l));
        v.push(Instruction::End);
        // negative sign
        v.push(Instruction::LocalGet(neg));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Sub);
        v.push(Instruction::LocalSet(ptr_l));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I64Const(45));
        v.push(Instruction::I32WrapI64);
        v.extend(self.emit_safe_store8());
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64Add);
        v.push(Instruction::LocalSet(len_l));
        v.push(Instruction::End);
        v
    }
}
