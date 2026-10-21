theory CLMM_Ledger
  imports CLMM_Dynamic CLMM_Reachable
begin

section \<open>v6 credit ledger: the internal-balance CLMM shell\<close>

text \<open>
\<paragraph>\<open>Provenance\<close> Draft spec for the v6 pool (2026-10-21): the v5
kernel (swap/mint/burn relations, this session) with the async
escrow/custody protocol REPLACED by an internal credit ledger -- the
Rhea/Ref model. Deposit once at the edge; every swap/LP op is one call
moving credits; withdraw once at the edge. Status: O1 DISCHARGED
2026-10-21 -- zero sorry; every lemma and theorem below is proven.
Still not in ROOT pending O2/O3 spec polish; the last check ran in a
throwaway LedgerCheck session (quick_and_dirty no longer needed by the
proofs, only kept so the check session can tolerate it if re-added).

\paragraph>\<open>What this theory is\<close> The solvency refinement of the
escrow shell. \<^term>\<open>CLMM_Escrow\<close> proved flow conservation
(reserve + credits = inflow - outflow); v6 strengthens it to BALANCE
backing: every credit is claimable against tokens the contract actually
holds. The market itself is an account (\<^term>\<open>mk\<close>), so a
swap is a pure transfer between accounts at a kernel-governed price.

\paragraph>\<open>What this theory claims (when discharged)\<close>
\begin{itemize}
  \item \<^term>\<open>solvent\<close> is an inductive invariant of
        \<^term>\<open>v6_reachable\<close>: per token, held = market + \<Sum> credits,
        all credits and market accounts nonnegative.
  \item Full backing corollary: no reachable state is a bank run --
        the contract can always pay every credit simultaneously.
  \item Async-edge no-op: a failed withdrawal re-credits exactly its
        debit; net positions are unchanged (the whole class the v5
        escrow protocol defended against imperatively, here proved absent).
  \item Kernel composition: the pool component of every reachable v6
        state is \<^term>\<open>reachable\<close> in the CLMM_Reachable sense, so
        every static-layer theorem applies to v6 pools verbatim.
\end{itemize}

\paragraph>\<open>What this theory does NOT claim\<close>
\begin{itemize}
  \item Collateral pricing of mint/burn (lq delta vs dx/dy): the
        abstract layer conserves tokens for ANY guarded (dx,dy); the
        "no unbacked liquidity" bound is kernel-adapter territory
        (open obligation O2).
  \item Integer rounding: this layer is over \<^typ>\<open>real\<close>, matching
        CLMM_Dynamic; Q64.64 fail-closed discipline lives in the
        parity-proven kernel and the OCaml differential oracle.
  \item Concurrency/reentrancy of the NEP-141 edge (single-receipt
        serialization is a chain-level fact, not a ledger fact).
\end{itemize}
\<close>

type_synonym user = nat

datatype tok = TX | TY

text \<open>Record fields: \<^term>\<open>pl\<close> the kernel state (pool, price);
\<^term>\<open>cr\<close> user credits; \<^term>\<open>hd\<close> actual NEP-141 balances
held by the contract; \<^term>\<open>mk\<close> the market account (the pool's
own claim); \<^term>\<open>hs\<close> the finite holder set;
\<^term>\<open>infl\<close>/\<^term>\<open>outfl\<close> the audit trail.\<close>

record v6 =
  pl    :: "pool \<times> real"
  cr    :: "user \<Rightarrow> tok \<Rightarrow> real"
  hd    :: "tok \<Rightarrow> real"
  mk    :: "tok \<Rightarrow> real"
  hs    :: "user set"
  infl  :: "tok \<Rightarrow> real"
  outfl :: "tok \<Rightarrow> real"

text \<open>Helpers for two-level function updates (user then token).\<close>

definition cr_upd :: "v6 \<Rightarrow> user \<Rightarrow> tok \<Rightarrow> real \<Rightarrow> user \<Rightarrow> tok \<Rightarrow> real"
  where "cr_upd e u t v = ((cr e)(u := (cr e u)(t := cr e u t + v)))"

definition cr_set :: "(user \<Rightarrow> tok \<Rightarrow> real) \<Rightarrow> user \<Rightarrow> tok \<Rightarrow> real
                     \<Rightarrow> user \<Rightarrow> tok \<Rightarrow> real"
  where "cr_set f u t v = (f(u := (f u)(t := v)))"

text \<open>Solvency. Equality is the honest invariant (same discipline as
lp_ok's share ledger): it holds at genesis (empty book, empty market)
and every op moves both sides, so a weaker bound could never be
restored. Equality is what makes full backing a corollary rather than
an assumption.\<close>

definition solvent :: "v6 \<Rightarrow> bool" where
  "solvent e \<longleftrightarrow>
     finite (hs e)
   \<and> (\<forall>u t. u \<notin> hs e \<longrightarrow> cr e u t = 0)
   \<and> (\<forall>u t. 0 \<le> cr e u t)
   \<and> (\<forall>t. 0 \<le> mk e t)
   \<and> (\<forall>t. hd e t = mk e t + sum (\<lambda>u. cr e u t) (hs e))
   \<and> (\<forall>t. hd e t = infl e t - outfl e t)
   \<and> clmm_state (fst (pl e)) (snd (pl e))"

subsection \<open>Sum lemmas (fun_upd bookkeeping)\<close>

lemma credit_sum_add:
  assumes fin: "finite H" and out: "u \<notin> H"
  shows "sum (\<lambda>x. ((cr e)(u := (cr e u)(t := cr e u t + v))) x t) (insert u H)
       = cr e u t + v + sum (\<lambda>x. cr e x t) H"
  using fin out
  by (induct H rule: finite_induct)
     (auto simp: fun_upd_other fun_upd_apply)

lemma credit_sum_sub:
  assumes fin: "finite H" and mem: "u \<in> H"
  shows "sum (\<lambda>x. ((cr e)(u := (cr e u)(t := cr e u t - v))) x t) H
       = sum (\<lambda>x. cr e x t) H - v"
proof -
  let ?f = "\<lambda>x. ((cr e)(u := (cr e u)(t := cr e u t - v))) x t"
  have upd_u: "?f u = cr e u t - v" by (simp add: fun_upd_apply)
  have key: "\<And>F. u \<notin> F \<Longrightarrow> sum ?f F = sum (\<lambda>x. cr e x t) F"
    by (rule sum.cong) (auto simp: fun_upd_other)
  have sr1: "sum ?f H = ?f u + sum ?f (H - {u})"
    using sum.remove[OF fin mem, of ?f] by simp
  have sr2: "sum (\<lambda>x. cr e x t) H = cr e u t + sum (\<lambda>x. cr e x t) (H - {u})"
    using sum.remove[OF fin mem, of "\<lambda>x. cr e x t"] by simp
  have kh: "sum ?f (H - {u}) = sum (\<lambda>x. cr e x t) (H - {u})"
    by (rule key) simp
  show ?thesis using sr1 sr2 upd_u kh by simp
qed

lemma credit_sum_bump:
  assumes fin: "finite H" and mem: "u \<in> H"
  shows "sum (\<lambda>x. ((cr e)(u := (cr e u)(t := cr e u t + v))) x t) H
       = sum (\<lambda>x. cr e x t) H + v"
proof -
  let ?f = "\<lambda>x. ((cr e)(u := (cr e u)(t := cr e u t + v))) x t"
  have upd_u: "?f u = cr e u t + v" by (simp add: fun_upd_apply)
  have key: "\<And>F. u \<notin> F \<Longrightarrow> sum ?f F = sum (\<lambda>x. cr e x t) F"
    by (rule sum.cong) (auto simp: fun_upd_other)
  have sr1: "sum ?f H = ?f u + sum ?f (H - {u})"
    using sum.remove[OF fin mem, of ?f] by simp
  have sr2: "sum (\<lambda>x. cr e x t) H = cr e u t + sum (\<lambda>x. cr e x t) (H - {u})"
    using sum.remove[OF fin mem, of "\<lambda>x. cr e x t"] by simp
  have kh: "sum ?f (H - {u}) = sum (\<lambda>x. cr e x t) (H - {u})"
    by (rule key) simp
  show ?thesis using sr1 sr2 upd_u kh by simp
qed

text \<open>Updating credit at (u,t) does not move any other token's sum.\<close>
lemma sum_upd_other_tok:
  fixes f :: "'u \<Rightarrow> 't \<Rightarrow> real" and g :: "real"
  assumes fin: "finite H" and tne: "t' \<noteq> t"
  shows "sum (\<lambda>x. ((f)(u := (f u)(t := g))) x t') H
       = sum (\<lambda>x. f x t') H"
  using fin
proof (induct rule: finite_induct)
  case empty thus ?case by simp
next
  case (insert w H)
  show ?case
  proof (cases "w = u")
    case True
    then show ?thesis
      using insert tne by (simp add: fun_upd_apply)
  next
    case False
    then show ?thesis
      using insert tne by (simp add: fun_upd_other)
  qed
qed

subsection \<open>Events as relations\<close>

text \<open>Edge: NEP-141 intake. Credit rises with the balance; user joins
the holder set (0-amount deposits are the caller's no-op, not ours).\<close>

definition v6_dep_rel :: "user \<Rightarrow> tok \<Rightarrow> real \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_dep_rel u t a e e' \<longleftrightarrow> 0 < a \<and>
     pl e' = pl e \<and> mk e' = mk e \<and> outfl e' = outfl e
   \<and> hd e' = (hd e)(t := hd e t + a)
   \<and> infl e' = (infl e)(t := infl e t + a)
   \<and> cr e' = (cr e)(u := (cr e u)(t := cr e u t + a))
   \<and> hs e' = insert u (hs e)"

text \<open>Edge: withdrawal. Debit credit and balance together; the payout
leg is a chain fact. On payout failure the A-leg is reversed by
v6_wdfail_rel.\<close>

definition v6_wd_rel :: "user \<Rightarrow> tok \<Rightarrow> real \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_wd_rel u t a e e' \<longleftrightarrow> 0 < a \<and> a \<le> cr e u t \<and>
     pl e' = pl e \<and> mk e' = mk e \<and> infl e' = infl e
   \<and> hd e' = (hd e)(t := hd e t - a)
   \<and> outfl e' = (outfl e)(t := outfl e t + a)
   \<and> cr e' = (cr e)(u := (cr e u)(t := cr e u t - a))
   \<and> hs e' = hs e"

text \<open>Async no-op: failed payout re-credits exactly the debit and
reverses the flow bookkeeping. Net worth untouched. The user joins the
holder set (a positive credit now exists) -- soundness of wdfail on an
ARBITRARY state needs this, not just post-wd states.\<close>

definition v6_wdfail_rel :: "user \<Rightarrow> tok \<Rightarrow> real \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_wdfail_rel u t a e e' \<longleftrightarrow> 0 < a \<and>
     pl e' = pl e \<and> mk e' = mk e \<and> infl e' = infl e
     \<and> hs e' = insert u (hs e)
   \<and> hd e' = (hd e)(t := hd e t + a)
   \<and> outfl e' = (outfl e)(t := outfl e t - a)
   \<and> cr e' = (cr e)(u := (cr e u)(t := cr e u t + a))"

text \<open>Market leg: swap of input \<^term>\<open>v\<close> (X-side, TX-input form;
TY-input mirror is O3) with kernel-witnessed output q.
The kernel owns the price; the ledger only moves accounts.\<close>

definition v6_swap_rel :: "user \<Rightarrow> real \<Rightarrow> real \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_swap_rel u v q e e' \<longleftrightarrow> 0 < v \<and> 0 \<le> q \<and> q \<le> mk e TY \<and> v \<le> cr e u TX
   \<and> swap_rel v (fst (pl e)) (snd (pl e)) (fst (pl e')) (snd (pl e'))
   \<and> cr e' = cr_set (cr_set (cr e) u TX (cr e u TX - v)) u TY (cr e u TY + q)
   \<and> mk e' = (mk e)(TX := mk e TX + v, TY := mk e TY - q)
   \<and> hd e' = hd e \<and> infl e' = infl e \<and> outfl e' = outfl e
   \<and> hs e' = hs e"

definition v6_swap_rel_TY :: "user \<Rightarrow> real \<Rightarrow> real \<Rightarrow> real \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_swap_rel_TY u q v w e e' \<longleftrightarrow> 0 < q \<and> 0 \<le> v
   \<and> q \<le> cr e u TY \<and> v \<le> mk e TX
   \<and> w < 0 \<and> swap_rel w (fst (pl e)) (snd (pl e)) (fst (pl e')) (snd (pl e'))
   \<and> cr e' = cr_set (cr_set (cr e) u TY (cr e u TY - q)) u TX (cr e u TX + v)
   \<and> mk e' = (mk e)(TY := mk e TY + q, TX := mk e TX - v)
   \<and> hd e' = hd e \<and> infl e' = infl e \<and> outfl e' = outfl e
   \<and> hs e' = hs e"

text \<open>LP mint from credit: kernel relation on the book, collateral
(dx,dy) moving user-credit to market. Guarded dx,dy only -- pricing is
O2. Burn is the mirror (collateral out, burn_rel on the book).\<close>

definition v6_mint_rel :: "user \<Rightarrow> real \<Rightarrow> int \<Rightarrow> int \<Rightarrow> real \<Rightarrow> real
                         \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_mint_rel u d a b dx dy e e' \<longleftrightarrow> 0 \<le> dx \<and> 0 \<le> dy
   \<and> dx \<le> cr e u TX \<and> dy \<le> cr e u TY
   \<and> mint_rel d a b (pl e) (pl e')
   \<and> cr e' = cr_set (cr_set (cr e) u TX (cr e u TX - dx)) u TY (cr e u TY - dy)
   \<and> mk e' = (mk e)(TX := mk e TX + dx, TY := mk e TY + dy)
   \<and> hd e' = hd e \<and> infl e' = infl e \<and> outfl e' = outfl e \<and> hs e' = hs e"

definition v6_burn_rel :: "user \<Rightarrow> real \<Rightarrow> int \<Rightarrow> int \<Rightarrow> real \<Rightarrow> real
                          \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_burn_rel u d a b dx dy e e' \<longleftrightarrow> 0 \<le> dx \<and> 0 \<le> dy
   \<and> burn_rel d a b (pl e) (pl e')
   \<and> dx \<le> mk e TX \<and> dy \<le> mk e TY
   \<and> cr e' = cr_set (cr_set (cr e) u TX (cr e u TX + dx)) u TY (cr e u TY + dy)
   \<and> mk e' = (mk e)(TX := mk e TX - dx, TY := mk e TY - dy)
   \<and> hd e' = hd e \<and> infl e' = infl e \<and> outfl e' = outfl e
   \<and> hs e' = insert u (hs e)"

text \<open>Treasury sweep (the DAT hook): fee mass leaves the market
account as an internal credit to the treasury user. Pure ledger move.\<close>

definition v6_sweep_rel :: "user \<Rightarrow> tok \<Rightarrow> real \<Rightarrow> v6 \<Rightarrow> v6 \<Rightarrow> bool" where
  "v6_sweep_rel u t w e e' \<longleftrightarrow> 0 < w \<and> w \<le> mk e t \<and>
     pl e' = pl e \<and> hd e' = hd e \<and> infl e' = infl e \<and> outfl e' = outfl e
   \<and> mk e' = (mk e)(t := mk e t - w)
   \<and> cr e' = (cr e)(u := (cr e u)(t := cr e u t + w))
   \<and> hs e' = insert u (hs e)"

inductive v6_reachable :: "v6 \<Rightarrow> bool" where
  v6_init:  "solvent e \<Longrightarrow> v6_reachable e"
| v6_dep:   "\<lbrakk>v6_reachable e; v6_dep_rel u t a e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_wd:    "\<lbrakk>v6_reachable e; v6_wd_rel u t a e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_wdf:   "\<lbrakk>v6_reachable e; v6_wdfail_rel u t a e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_swp:   "\<lbrakk>v6_reachable e; v6_swap_rel u v q e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_mnt:   "\<lbrakk>v6_reachable e; v6_mint_rel u d a b dx dy e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_brn:   "\<lbrakk>v6_reachable e; v6_burn_rel u d a b dx dy e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_swp2:  "\<lbrakk>v6_reachable e; v6_sweep_rel u t w e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"
| v6_swpTY: "\<lbrakk>v6_reachable e; v6_swap_rel_TY u q v w e e'\<rbrakk> \<Longrightarrow> v6_reachable e'"

text \<open>Generic sum-transfer: g differs from f at u only (function level),
with a known delta at token t.\<close>

lemma sum_upd_present:
  fixes f :: "'u \<Rightarrow> 't \<Rightarrow> real"
  assumes fin: "finite H" and mem: "u \<in> H"
    and eq: "\<And>x. x \<noteq> u \<Longrightarrow> g x = f x"
    and gt: "g u t = f u t + d"
  shows "sum (\<lambda>x. g x t) H = sum (\<lambda>x. f x t) H + d"
proof -
  have s1: "sum (\<lambda>x. g x t) H = g u t + sum (\<lambda>x. g x t) (H - {u})"
    using sum.remove[OF fin mem, of "\<lambda>x. g x t"] by simp
  have s2: "sum (\<lambda>x. g x t) (H - {u}) = sum (\<lambda>x. f x t) (H - {u})"
    by (rule sum.cong) (use eq in auto)
  have s3: "sum (\<lambda>x. f x t) H = f u t + sum (\<lambda>x. f x t) (H - {u})"
    using sum.remove[OF fin mem, of "\<lambda>x. f x t"] by simp
  show ?thesis using s1 s2 s3 gt by linarith
qed

lemma sum_upd_absent:
  fixes f :: "'u \<Rightarrow> 't \<Rightarrow> real"
  assumes uH: "u \<notin> H" and eq: "\<And>x. x \<noteq> u \<Longrightarrow> g x = f x"
  shows "sum (\<lambda>x. g x t) H = sum (\<lambda>x. f x t) H"
  by (metis eq uH sum.cong)

subsection \<open>Preservation\<close>

lemma dep_preserves_solvent:
  assumes r: "solvent e" and s: "v6_dep_rel u t a e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto
  note rel = s[unfolded v6_dep_rel_def, simplified]
  from rel have pos: "0 < a" by simp
  from rel have hs': "hs e' = insert u (hs e)" by simp
  have fin': "finite (hs e')" using fin hs' by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
  proof -
    fix x t' assume x: "x \<notin> hs e'"
    then have xu: "x \<noteq> u" using hs' by simp
    from x have xh: "x \<notin> hs e" using hs' by simp
    show "cr e' x t' = 0"
      using rel xu zo[OF xh] by simp
  qed
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
  proof -
    fix x t' show "0 \<le> cr e' x t'"
      using rel pos nn[of x t'] by auto
  qed
  have mk': "\<And>t'. mk e' t' = mk e t'" using rel by simp
  have mkn': "\<And>t'. 0 \<le> mk e' t'" using mk' mkn by simp
  have hd_T: "hd e' t = hd e t + a" and hd_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> hd e' t' = hd e t'"
    using rel by auto
  have bal_T: "hd e t = mk e t + sum (\<lambda>x. cr e x t) (hs e)"
    and bal_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    using bal by auto
  have sum_T: "sum (\<lambda>x. cr e' x t) (hs e')
             = sum (\<lambda>x. cr e x t) (hs e) + a"
  proof (cases "u \<in> hs e")
    case True
    have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
    then show ?thesis
      using rel credit_sum_bump[OF fin True, of e t a] hs' by simp
  next
    case False
    then show ?thesis
      using rel zo[OF False, of t] credit_sum_add[OF fin False, of e t a] hs' by simp
  qed
  have sum_O: "\<And>t'. t' \<noteq> t \<Longrightarrow>
      sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
  proof -
    fix t' assume tne: "t' \<noteq> t"
    have core: "sum (\<lambda>x. cr e' x t') (hs e) = sum (\<lambda>x. cr e x t') (hs e)"
      using rel tne sum_upd_other_tok[OF fin tne, of "cr e" u "cr e u t + a"]
      by simp
    show "sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
    proof (cases "u \<in> hs e")
      case True
      then show ?thesis using rel core hs' by (simp add: insert_absorb)
    next
      case False
      have s1: "sum (\<lambda>x. cr e' x t') (insert u (hs e))
              = cr e' u t' + sum (\<lambda>x. cr e' x t') (hs e)"
        using sum.insert[OF fin False, of "\<lambda>x. cr e' x t'"] by simp
      have cr_u: "cr e' u t' = cr e u t'" using rel tne by simp
      show ?thesis
        using s1 cr_u core zo[OF False, of t'] rel hs' by simp
    qed
  qed
  have mk_t: "mk e' t = mk e t" and mk_o: "\<And>t'. t' \<noteq> t \<Longrightarrow> mk e' t' = mk e t'"
    using rel by auto
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
  proof -
    fix t' show "hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
    proof (cases "t' = t")
      case True
      then show ?thesis
        using hd_T mk_t sum_T bal_T by simp
    next
      case False
      then show ?thesis
        using hd_O[OF False] mk_o[OF False] sum_O[OF False] bal_O[OF False] by simp
    qed
  qed
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
  proof -
    fix t' show "hd e' t' = infl e' t' - outfl e' t'"
      using rel flw[of t'] hd_T hd_O by (cases "t' = t") auto
  qed
  have pl': "pl e' = pl e" using rel by simp
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs pl' by auto
qed

lemma wd_preserves_solvent:
  assumes r: "solvent e" and s: "v6_wd_rel u t a e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_wd_rel_def]
  from rel have pos: "0 < a" and le: "a \<le> cr e u t" by auto
  from rel have hse: "hs e' = hs e" by simp
  have mem: "u \<in> hs e" using zo le pos by (cases "u \<in> hs e") auto
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x"
    using rel by simp
  have fin': "finite (hs e')" using rel fin by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hse by auto
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
    using rel le nn by (cases "x = u") auto
  have mk': "\<And>t'. mk e' t' = mk e t'" using rel by simp
  have mkn': "\<And>t'. 0 \<le> mk e' t'" using mk' mkn by simp
  have cr_u: "cr e' u t = cr e u t - a" using rel by auto
  have s1: "sum (\<lambda>x. cr e' x t) (hs e) = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e - {u})"
    using sum.remove[OF fin mem, of "\<lambda>x. cr e' x t"] by simp
  have s2: "sum (\<lambda>x. cr e' x t) (hs e - {u}) = sum (\<lambda>x. cr e x t) (hs e - {u})"
  proof (rule sum.cong)
    show "hs e - {u} = hs e - {u}" by simp
  next
    fix x assume xH: "x \<in> hs e - {u}"
    then have xu: "x \<noteq> u" by blast
    with eqf have feq: "cr e' x = cr e x" by simp
    then show "cr e' x t = cr e x t" by simp
  qed
  have s3: "sum (\<lambda>x. cr e x t) (hs e) = cr e u t + sum (\<lambda>x. cr e x t) (hs e - {u})"
    using sum.remove[OF fin mem, of "\<lambda>x. cr e x t"] by simp
  have core: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e) - a"
    using s1 s2 s3 cr_u by simp
  have sum_T: "sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) - a"
    using hse core by simp
  have sum_O: "\<And>t'. t' \<noteq> t \<Longrightarrow>
      sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
  proof -
    fix t' assume tne: "t' \<noteq> t"
    show "sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
      using rel hse tne
        sum_upd_other_tok[OF fin tne, of "cr e" u "cr e u t - a"] by simp
  qed
  have hd_T: "hd e' t = hd e t - a"
    and hd_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> hd e' t' = hd e t'"
    and out_T: "outfl e' t = outfl e t + a"
    and out_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> outfl e' t' = outfl e t'" using rel by auto
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
    using rel hd_T hd_O mk' sum_T sum_O bal by (cases "t' = t") auto
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using rel hd_T hd_O out_T out_O flw by (cases "t' = t") auto
  have pl': "pl e' = pl e" using rel by simp
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs pl' by auto
qed

lemma wdfail_preserves_solvent:
  assumes r: "solvent e" and s: "v6_wdfail_rel u t a e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_wdfail_rel_def]
  from rel have pos: "0 < a" by simp
  from rel have hs': "hs e' = insert u (hs e)" by simp
  have fin': "finite (hs e')" using rel fin by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hs' by (auto simp: cr_set_def)
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
    using rel pos nn by (cases "x = u") auto
  have mk': "\<And>t'. mk e' t' = mk e t'" using rel by simp
  have mkn': "\<And>t'. 0 \<le> mk e' t'" using mk' mkn by simp
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x" using rel by (simp add: cr_set_def)
  have cr_u: "cr e' u t = cr e u t + a" using rel by auto
  have sum_T: "sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + a"
  proof (cases "u \<in> hs e")
    case True
    have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
    have s1: "sum (\<lambda>x. cr e' x t) (hs e) = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e' x t"] by simp
    have s2: "sum (\<lambda>x. cr e' x t) (hs e - {u}) = sum (\<lambda>x. cr e x t) (hs e - {u})"
      by (rule sum.cong) (use eqf in auto)
    have s3: "sum (\<lambda>x. cr e x t) (hs e) = cr e u t + sum (\<lambda>x. cr e x t) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e x t"] by simp
    have core: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e) + a"
      using s1 s2 s3 cr_u by simp
    then show ?thesis using hs' ins by metis
  next
    case False
    have s1: "sum (\<lambda>x. cr e' x t) (insert u (hs e))
            = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e)"
      using sum.insert[OF fin False, of "\<lambda>x. cr e' x t"] by simp
    have cr_u: "cr e' u t = cr e u t + a" using rel by auto
    have s2b: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e)"
    proof (rule sum.cong)
      show "hs e = hs e" by simp
    next
      fix x assume xH: "x \<in> hs e"
      then have xu: "x \<noteq> u" using False by blast
      with eqf have feq: "cr e' x = cr e x" by simp
      then show "cr e' x t = cr e x t" by simp
    qed
    show ?thesis
      using s1 cr_u zo[OF False, of t] s2b rel hs' by simp
  qed
  have sum_O: "\<And>t'. t' \<noteq> t \<Longrightarrow>
      sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
  proof -
    fix t' assume tne: "t' \<noteq> t"
    show "sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
    proof (cases "u \<in> hs e")
      case True
      have goal': "sum (\<lambda>x. cr e' x t') (hs e) = sum (\<lambda>x. cr e x t') (hs e)"
      proof (rule sum.cong)
        show "hs e = hs e" by simp
      next
        fix x assume xH: "x \<in> hs e"
        show "cr e' x t' = cr e x t'"
          using rel tne by (cases "x = u") (auto simp: cr_set_def)
      qed
      have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
      then show ?thesis using hs' goal' ins by metis
    next
      case False
      have s1: "sum (\<lambda>x. cr e' x t') (insert u (hs e))
              = cr e' u t' + sum (\<lambda>x. cr e' x t') (hs e)"
        using sum.insert[OF fin False, of "\<lambda>x. cr e' x t'"] by simp
      have cr_u: "cr e' u t' = cr e u t'" using rel tne by simp
      have s2b: "sum (\<lambda>x. cr e' x t') (hs e) = sum (\<lambda>x. cr e x t') (hs e)"
      proof (rule sum.cong)
        show "hs e = hs e" by simp
      next
        fix x assume xH: "x \<in> hs e"
        then have xu: "x \<noteq> u" using False by blast
        with eqf have feq: "cr e' x = cr e x" by simp
        then show "cr e' x t' = cr e x t'" by simp
      qed
      show ?thesis
        using s1 cr_u zo[OF False, of t'] s2b rel hs' by simp
    qed
  qed
  have hd_T: "hd e' t = hd e t + a"
    and hd_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> hd e' t' = hd e t'"
    and out_T: "outfl e' t = outfl e t - a"
    and out_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> outfl e' t' = outfl e t'" using rel by auto
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
    using rel hd_T hd_O mk' sum_T sum_O bal by (cases "t' = t") auto
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using rel hd_T hd_O out_T out_O flw by (cases "t' = t") auto
  have pl': "pl e' = pl e" using rel by simp
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs pl' by auto
qed

lemma swap_preserves_solvent:
  assumes r: "solvent e" and s: "v6_swap_rel u v q e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_swap_rel_def]
  from rel have pos: "0 < v" and vle: "v \<le> cr e u TX" and qle: "q \<le> mk e TY"
    and krel: "swap_rel v (fst (pl e)) (snd (pl e)) (fst (pl e')) (snd (pl e'))"
    by auto
  from rel have hse: "hs e' = hs e" and hde: "hd e' = hd e"
    and infle: "infl e' = infl e" and outfle: "outfl e' = outfl e" by auto
  have mem: "u \<in> hs e" using zo vle pos by (cases "u \<in> hs e") auto
  have fin': "finite (hs e')" using rel fin by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hse by (auto simp: cr_set_def)
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x" using rel by (simp add: cr_set_def)
  have crTX: "cr e' u TX = cr e u TX - v"
    and crTY: "cr e' u TY = cr e u TY + q" using rel by (simp_all add: cr_set_def)
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
  proof -
    fix x t' show "0 \<le> cr e' x t'"
    proof (cases "x = u")
      case True
      then show ?thesis
        using rel crTX crTY pos vle nn by (cases "t'") (auto simp: cr_set_def)
    next
      case False
      then have "cr e' x t' = cr e x t'" using eqf by simp
      then show ?thesis using nn by simp
    qed
  qed
  have mkTX: "mk e' TX = mk e TX + v" and mkTY: "mk e' TY = mk e TY - q"
    using rel by auto
  have mkn': "\<And>t'. 0 \<le> mk e' t'"
  proof -
    fix t'
    show "0 \<le> mk e' t'"
    proof (cases "t'")
    case TX
    then show ?thesis using mkTX mkn pos by simp
  next
    case TY
    then show ?thesis using mkTY mkn qle by simp
    qed
  qed
  have sumT: "\<And>t d'. cr e' u t = cr e u t + d' \<Longrightarrow>
      sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + d'"
  proof -
    fix t d' assume gt: "cr e' u t = cr e u t + d'"
    show "sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + d'"
    proof (cases "u \<in> hs e")
      case True
      have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
      have s1: "sum (\<lambda>x. cr e' x t) (hs e) = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e - {u})"
        using sum.remove[OF fin True, of "\<lambda>x. cr e' x t"] by simp
      have s2: "sum (\<lambda>x. cr e' x t) (hs e - {u}) = sum (\<lambda>x. cr e x t) (hs e - {u})"
        by (rule sum.cong) (use eqf in auto)
      have s3: "sum (\<lambda>x. cr e x t) (hs e) = cr e u t + sum (\<lambda>x. cr e x t) (hs e - {u})"
        using sum.remove[OF fin True, of "\<lambda>x. cr e x t"] by simp
      have core: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e) + d'"
        using s1 s2 s3 gt by simp
      then show ?thesis using hse ins by metis
    next
      case False
      have zu: "cr e u TX = 0" using zo False by simp
      with vle pos have False by simp
      then show ?thesis ..
    qed
  qed
  have sumTX: "sum (\<lambda>x. cr e' x TX) (hs e') = sum (\<lambda>x. cr e x TX) (hs e) - v"
    using sumT crTX by simp
  have sumTY: "sum (\<lambda>x. cr e' x TY) (hs e') = sum (\<lambda>x. cr e x TY) (hs e) + q"
    using sumT crTY by simp
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
  proof -
    fix t' show "hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
      using hde hse bal[of TX] bal[of TY] mkTX mkTY sumTX sumTY by (cases "t'") auto
  qed
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using hde infle outfle flw by simp
  have cs': "clmm_state (fst (pl e')) (snd (pl e'))"
    using swap_preserves[OF cs krel] .
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs' by auto
qed

lemma mint_preserves_solvent:
  assumes r: "solvent e" and s: "v6_mint_rel u d a b dx dy e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_mint_rel_def]
  from rel have krel: "mint_rel d a b (pl e) (pl e')"
    and dxn: "0 \<le> dx" and dyn: "0 \<le> dy"
    and dxle: "dx \<le> cr e u TX" and dyle: "dy \<le> cr e u TY" by auto
  from rel have hse: "hs e' = hs e" and hde: "hd e' = hd e"
    and infle: "infl e' = infl e" and outfle: "outfl e' = outfl e" by auto
  have fin': "finite (hs e')" using rel fin by simp
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x" using rel by (simp add: cr_set_def)
  have crTX: "cr e' u TX = cr e u TX - dx"
    and crTY: "cr e' u TY = cr e u TY - dy" using rel by (simp_all add: cr_set_def)
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hse by (auto simp: cr_set_def)
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
  proof -
    fix x t' show "0 \<le> cr e' x t'"
    proof (cases "x = u")
      case True
      then show ?thesis using crTX crTY dxle dyle by (cases "t'") (auto simp: cr_set_def)
    next
      case False
      then show ?thesis using rel nn by (auto simp: cr_set_def)
    qed
  qed
  have mkTX: "mk e' TX = mk e TX + dx" and mkTY: "mk e' TY = mk e TY + dy"
    using rel by auto
  have mkn': "\<And>t'. 0 \<le> mk e' t'"
  proof -
    fix t'
    show "0 \<le> mk e' t'"
    proof (cases "t'")
    case TX
    then show ?thesis using mkTX mkn dxn by simp
  next
    case TY
    then show ?thesis using mkTY mkn dyn by simp
    qed
  qed
  have sumTX: "sum (\<lambda>x. cr e' x TX) (hs e') = sum (\<lambda>x. cr e x TX) (hs e) - dx"
  proof (cases "u \<in> hs e")
    case True
    have s1: "sum (\<lambda>x. cr e' x TX) (hs e) = cr e' u TX + sum (\<lambda>x. cr e' x TX) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e' x TX"] by simp
    have s2: "sum (\<lambda>x. cr e' x TX) (hs e - {u}) = sum (\<lambda>x. cr e x TX) (hs e - {u})"
      by (rule sum.cong) (use eqf True in auto)
    have s3: "sum (\<lambda>x. cr e x TX) (hs e) = cr e u TX + sum (\<lambda>x. cr e x TX) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e x TX"] by simp
    show ?thesis using s1 s2 s3 crTX hse by simp
  next
    case False
    have zu: "cr e u TX = 0" using zo False by simp
    have dx0: "dx = 0" using dxn dxle zu by linarith
    have s2c: "sum (\<lambda>x. cr e' x TX) (hs e) = sum (\<lambda>x. cr e x TX) (hs e)"
    proof (rule sum.cong)
      show "hs e = hs e" by simp
    next
      fix x assume xH: "x \<in> hs e"
      show "cr e' x TX = cr e x TX"
        using dx0 rel by (cases "x = u") (auto simp: cr_set_def)
    qed
    show ?thesis using s2c dx0 hse by simp
  qed
  have sumTY: "sum (\<lambda>x. cr e' x TY) (hs e') = sum (\<lambda>x. cr e x TY) (hs e) - dy"
  proof (cases "u \<in> hs e")
    case True
    have s1: "sum (\<lambda>x. cr e' x TY) (hs e) = cr e' u TY + sum (\<lambda>x. cr e' x TY) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e' x TY"] by simp
    have s2: "sum (\<lambda>x. cr e' x TY) (hs e - {u}) = sum (\<lambda>x. cr e x TY) (hs e - {u})"
      by (rule sum.cong) (use eqf True in auto)
    have s3: "sum (\<lambda>x. cr e x TY) (hs e) = cr e u TY + sum (\<lambda>x. cr e x TY) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e x TY"] by simp
    show ?thesis using s1 s2 s3 crTY hse by simp
  next
    case False
    have zu: "cr e u TY = 0" using zo False by simp
    have dy0: "dy = 0" using dyn dyle zu by linarith
    have s2c: "sum (\<lambda>x. cr e' x TY) (hs e) = sum (\<lambda>x. cr e x TY) (hs e)"
    proof (rule sum.cong)
      show "hs e = hs e" by simp
    next
      fix x assume xH: "x \<in> hs e"
      show "cr e' x TY = cr e x TY"
        using dy0 rel by (cases "x = u") (auto simp: cr_set_def)
    qed
    show ?thesis using s2c dy0 hse by simp
  qed
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
  proof -
    fix t' show "hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
      using hde hse bal[of TX] bal[of TY] mkTX mkTY sumTX sumTY by (cases "t'") auto
  qed
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using hde infle outfle flw by simp
  have krel2: "mint_rel d a b (fst (pl e), snd (pl e)) (fst (pl e'), snd (pl e'))"
    using krel by simp
  have cs': "clmm_state (fst (pl e')) (snd (pl e'))"
    using mint_preserves[OF cs krel2] .
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs' by auto
qed

lemma burn_preserves_solvent:
  assumes r: "solvent e" and s: "v6_burn_rel u d a b dx dy e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_burn_rel_def]
  from rel have krel: "burn_rel d a b (pl e) (pl e')"
    and dxn: "0 \<le> dx" and dyn: "0 \<le> dy"
    and dxle: "dx \<le> mk e TX" and dyle: "dy \<le> mk e TY" by auto
  from rel have hs': "hs e' = insert u (hs e)" and hde: "hd e' = hd e"
    and infle: "infl e' = infl e" and outfle: "outfl e' = outfl e" by auto
  have fin': "finite (hs e')" using rel fin by simp
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x" using rel by (simp add: cr_set_def)
  have crTX: "cr e' u TX = cr e u TX + dx"
    and crTY: "cr e' u TY = cr e u TY + dy" using rel by (simp_all add: cr_set_def)
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
  proof -
    fix x t' show "0 \<le> cr e' x t'"
    proof (cases "x = u")
      case True
      then show ?thesis
        using rel crTX crTY dxn dyn nn by (cases "t'") (auto simp: cr_set_def)
    next
      case False
      then have "cr e' x t' = cr e x t'" using eqf by simp
      then show ?thesis using nn by simp
    qed
  qed
  have mkTX: "mk e' TX = mk e TX - dx" and mkTY: "mk e' TY = mk e TY - dy"
    using rel by auto
  have mkn': "\<And>t'. 0 \<le> mk e' t'"
  proof -
    fix t'
    show "0 \<le> mk e' t'"
    proof (cases "t'")
    case TX
    then show ?thesis using mkTX mkn dxle by simp
  next
    case TY
    then show ?thesis using mkTY mkn dyle by simp
    qed
  qed
  have sumT: "\<And>t d'. cr e' u t = cr e u t + d' \<Longrightarrow>
      sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + d'"
  proof -
    fix t d' assume gt: "cr e' u t = cr e u t + d'"
    show "sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + d'"
    proof (cases "u \<in> hs e")
      case True
      have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
    have s1: "sum (\<lambda>x. cr e' x t) (hs e) = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e' x t"] by simp
    have s2: "sum (\<lambda>x. cr e' x t) (hs e - {u}) = sum (\<lambda>x. cr e x t) (hs e - {u})"
      by (rule sum.cong) (use eqf in auto)
    have s3: "sum (\<lambda>x. cr e x t) (hs e) = cr e u t + sum (\<lambda>x. cr e x t) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e x t"] by simp
    have core: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e) + d'"
      using s1 s2 s3 gt by simp
      then show ?thesis using hs' ins by metis
    next
      case False
      have s1: "sum (\<lambda>x. cr e' x t) (insert u (hs e))
              = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e)"
        using sum.insert[OF fin False, of "\<lambda>x. cr e' x t"] by simp
      have s2b: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e)"
      proof (rule sum.cong)
        show "hs e = hs e" by simp
      next
        fix x assume xH: "x \<in> hs e"
        then have xu: "x \<noteq> u" using False by blast
        with eqf have feq: "cr e' x = cr e x" by simp
        then show "cr e' x t = cr e x t" by simp
      qed
      show ?thesis
        using s1 gt zo[OF False, of t] s2b rel hs' by simp
    qed
  qed
  have sumTX: "sum (\<lambda>x. cr e' x TX) (hs e') = sum (\<lambda>x. cr e x TX) (hs e) + dx"
    using sumT crTX dxn by simp
  have sumTY: "sum (\<lambda>x. cr e' x TY) (hs e') = sum (\<lambda>x. cr e x TY) (hs e) + dy"
    using sumT crTY dyn by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hs' by (auto simp: cr_set_def)
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
  proof -
    fix t'
    have bX: "hd e TX = mk e' TX + sum (\<lambda>x. cr e' x TX) (hs e')"
      using bal[of TX] mkTX sumTX by simp
    have bY: "hd e TY = mk e' TY + sum (\<lambda>x. cr e' x TY) (hs e')"
      using bal[of TY] mkTY sumTY by simp
    show "hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
      using hde bX bY by (cases "t'") (metis)+
  qed
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using hde infle outfle flw by simp
  have krel2: "burn_rel d a b (fst (pl e), snd (pl e)) (fst (pl e'), snd (pl e'))"
    using krel by simp
  have cs': "clmm_state (fst (pl e')) (snd (pl e'))"
    using burn_preserves[OF cs krel2] .
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs' by auto
qed

lemma sweep_preserves_solvent:
  assumes r: "solvent e" and s: "v6_sweep_rel u t w e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_sweep_rel_def]
  from rel have pos: "0 < w" and wle: "w \<le> mk e t" by auto
  from rel have hs': "hs e' = insert u (hs e)" and hde: "hd e' = hd e"
    and infle: "infl e' = infl e" and outfle: "outfl e' = outfl e"
    and ple: "pl e' = pl e" by auto
  have fin': "finite (hs e')" using rel fin by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hs' by (auto simp: cr_set_def)
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
    using rel pos nn by (cases "x = u") auto
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x" using rel by (simp add: cr_set_def)
  have cr_u: "cr e' u t = cr e u t + w" using rel by simp
  have sum_T: "sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + w"
  proof (cases "u \<in> hs e")
    case True
    have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
    have s1: "sum (\<lambda>x. cr e' x t) (hs e) = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e' x t"] by simp
    have s2: "sum (\<lambda>x. cr e' x t) (hs e - {u}) = sum (\<lambda>x. cr e x t) (hs e - {u})"
      by (rule sum.cong) (use eqf in auto)
    have s3: "sum (\<lambda>x. cr e x t) (hs e) = cr e u t + sum (\<lambda>x. cr e x t) (hs e - {u})"
      using sum.remove[OF fin True, of "\<lambda>x. cr e x t"] by simp
    have core: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e) + w"
      using s1 s2 s3 cr_u by simp
    then show ?thesis using hs' ins by metis
  next
    case False
    have s1: "sum (\<lambda>x. cr e' x t) (insert u (hs e))
            = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e)"
      using sum.insert[OF fin False, of "\<lambda>x. cr e' x t"] by simp
    have s2b: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e)"
    proof (rule sum.cong)
      show "hs e = hs e" by simp
    next
      fix x assume xH: "x \<in> hs e"
      then have xu: "x \<noteq> u" using False by blast
      with eqf have feq: "cr e' x = cr e x" by simp
      then show "cr e' x t = cr e x t" by simp
    qed
    show ?thesis
      using s1 cr_u zo[OF False, of t] s2b rel hs' by simp
  qed
  have sum_O: "\<And>t'. t' \<noteq> t \<Longrightarrow>
      sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
  proof -
    fix t' assume tne: "t' \<noteq> t"
    show "sum (\<lambda>x. cr e' x t') (hs e') = sum (\<lambda>x. cr e x t') (hs e)"
    proof (cases "u \<in> hs e")
      case True
      have goal': "sum (\<lambda>x. cr e' x t') (hs e) = sum (\<lambda>x. cr e x t') (hs e)"
      proof (rule sum.cong)
        show "hs e = hs e" by simp
      next
        fix x assume xH: "x \<in> hs e"
        show "cr e' x t' = cr e x t'"
          using rel tne by (cases "x = u") (auto simp: cr_set_def)
      qed
      have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
      then show ?thesis using hs' goal' ins by metis
    next
      case False
      have s1: "sum (\<lambda>x. cr e' x t') (insert u (hs e))
              = cr e' u t' + sum (\<lambda>x. cr e' x t') (hs e)"
        using sum.insert[OF fin False, of "\<lambda>x. cr e' x t'"] by simp
      have cr_u: "cr e' u t' = cr e u t'" using rel tne by simp
      have s2b: "sum (\<lambda>x. cr e' x t') (hs e) = sum (\<lambda>x. cr e x t') (hs e)"
      proof (rule sum.cong)
        show "hs e = hs e" by simp
      next
        fix x assume xH: "x \<in> hs e"
        then have xu: "x \<noteq> u" using False by blast
        with eqf have feq: "cr e' x = cr e x" by simp
        then show "cr e' x t' = cr e x t'" by simp
      qed
      show ?thesis
        using s1 cr_u zo[OF False, of t'] s2b rel hs' by simp
    qed
  qed
  have mk_T: "mk e' t = mk e t - w"
    and mk_O: "\<And>t'. t' \<noteq> t \<Longrightarrow> mk e' t' = mk e t'" using rel by auto
  have mkn': "\<And>t'. 0 \<le> mk e' t'"
    using rel wle mkn mk_T mk_O by (cases "t' = t") auto
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
  proof -
    fix t'
    have bT: "hd e t = mk e' t + sum (\<lambda>x. cr e' x t) (hs e')"
      using bal[of t] mk_T sum_T by simp
    have bO: "\<And>t''. t'' \<noteq> t \<Longrightarrow> hd e t'' = mk e' t'' + sum (\<lambda>x. cr e' x t'') (hs e')"
      using bal mk_O sum_O by auto
    show "hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
      using hde bT bO by (cases "t' = t") auto
  qed
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using hde infle outfle flw by simp
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs ple by auto
qed

subsection \<open>O3: the TY-input swap direction\<close>

text \<open>
Mirror of \<^term>\<open>v6_swap_rel\<close>: the user pays TY-credits (input
\<^term>\<open>q\<close>) and receives TX-credits (output \<^term>\<open>v\<close>); per the
kernel convention the displacement \<^term>\<open>w\<close> is negative. Solvency
preservation is the same argument with the token roles exchanged.
\<close>

lemma swapTY_preserves_solvent:
  assumes r: "solvent e" and s: "v6_swap_rel_TY u q v w e e'"
  shows "solvent e'"
proof -
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto

  note rel = s[unfolded v6_swap_rel_TY_def]
  from rel have pos: "0 < q" and vge: "0 \<le> v"
    and qle: "q \<le> cr e u TY" and vle: "v \<le> mk e TX"
    and krel: "swap_rel w (fst (pl e)) (snd (pl e)) (fst (pl e')) (snd (pl e'))"
    by auto
  from rel have hse: "hs e' = hs e" and hde: "hd e' = hd e"
    and infle: "infl e' = infl e" and outfle: "outfl e' = outfl e" by auto
  have mem: "u \<in> hs e" using zo qle pos by (cases "u \<in> hs e") auto
  have fin': "finite (hs e')" using rel fin by simp
  have zo': "\<And>x t'. x \<notin> hs e' \<Longrightarrow> cr e' x t' = 0"
    using rel zo hse by (auto simp: cr_set_def)
  have eqf: "\<And>x. x \<noteq> u \<Longrightarrow> cr e' x = cr e x" using rel by (simp add: cr_set_def)
  have crTY: "cr e' u TY = cr e u TY - q"
    and crTX: "cr e' u TX = cr e u TX + v" using rel by (simp_all add: cr_set_def)
  have nn': "\<And>x t'. 0 \<le> cr e' x t'"
  proof -
    fix x t' show "0 \<le> cr e' x t'"
    proof (cases "x = u")
      case True
      then show ?thesis
        using crTX crTY qle vge nn by (cases "t'") (auto simp: cr_set_def)
    next
      case False
      then have "cr e' x t' = cr e x t'" using eqf by simp
      then show ?thesis using nn by simp
    qed
  qed
  have mkTY: "mk e' TY = mk e TY + q" and mkTX: "mk e' TX = mk e TX - v"
    using rel by auto
  have mkn': "\<And>t'. 0 \<le> mk e' t'"
  proof -
    fix t'
    show "0 \<le> mk e' t'"
    proof (cases "t'")
    case TX
    then show ?thesis using mkTX mkn vle by simp
  next
    case TY
    then show ?thesis using mkTY mkn pos by simp
    qed
  qed
  have sumT: "\<And>t d'. cr e' u t = cr e u t + d' \<Longrightarrow>
      sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + d'"
  proof -
    fix t d' assume gt: "cr e' u t = cr e u t + d'"
    show "sum (\<lambda>x. cr e' x t) (hs e') = sum (\<lambda>x. cr e x t) (hs e) + d'"
    proof (cases "u \<in> hs e")
      case True
      have ins: "insert u (hs e) = hs e" using True by (rule insert_absorb)
      have s1: "sum (\<lambda>x. cr e' x t) (hs e) = cr e' u t + sum (\<lambda>x. cr e' x t) (hs e - {u})"
        using sum.remove[OF fin True, of "\<lambda>x. cr e' x t"] by simp
      have s2: "sum (\<lambda>x. cr e' x t) (hs e - {u}) = sum (\<lambda>x. cr e x t) (hs e - {u})"
      proof (rule sum.cong)
        show "hs e - {u} = hs e - {u}" by simp
      next
        fix x assume xH: "x \<in> hs e - {u}"
        then have xu: "x \<noteq> u" by blast
        with eqf have feq: "cr e' x = cr e x" by simp
        then show "cr e' x t = cr e x t" by simp
      qed
      have s3: "sum (\<lambda>x. cr e x t) (hs e) = cr e u t + sum (\<lambda>x. cr e x t) (hs e - {u})"
        using sum.remove[OF fin True, of "\<lambda>x. cr e x t"] by simp
      have core: "sum (\<lambda>x. cr e' x t) (hs e) = sum (\<lambda>x. cr e x t) (hs e) + d'"
        using s1 s2 s3 gt by simp
      then show ?thesis using hse ins by metis
    next
      case False
      have zu: "cr e u TY = 0" using zo False by simp
      with qle pos have False by simp
      then show ?thesis ..
    qed
  qed
  have sumTY: "sum (\<lambda>x. cr e' x TY) (hs e') = sum (\<lambda>x. cr e x TY) (hs e) - q"
    using sumT crTY by simp
  have sumTX: "sum (\<lambda>x. cr e' x TX) (hs e') = sum (\<lambda>x. cr e x TX) (hs e) + v"
    using sumT crTX by simp
  have bal': "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
  proof -
    fix t' show "hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
      using hde hse bal[of TX] bal[of TY] mkTX mkTY sumTX sumTY by (cases "t'") auto
  qed
  have flw': "\<And>t'. hd e' t' = infl e' t' - outfl e' t'"
    using hde infle outfle flw by simp
  have cs': "clmm_state (fst (pl e')) (snd (pl e'))"
    using swap_preserves[OF cs krel] .
  show ?thesis
    unfolding solvent_def
    using fin' zo' nn' mkn' bal' flw' cs' by auto
qed

theorem v6_reachable_solvent:
  assumes "v6_reachable e"
  shows "solvent e"
  using assms
proof (induction rule: v6_reachable.induct)
  case (v6_init e) thus ?case by simp
next
  case (v6_dep u t a e e') thus ?case using dep_preserves_solvent by simp
next
  case (v6_wd u t a e e') thus ?case using wd_preserves_solvent by simp
next
  case (v6_wdf u t a e e') thus ?case using wdfail_preserves_solvent by simp
next
  case (v6_swp u v q e e') thus ?case using swap_preserves_solvent by simp
next
  case (v6_mnt u d a b dx dy e e') thus ?case using mint_preserves_solvent by simp
next
  case (v6_brn u d a b dx dy e e') thus ?case using burn_preserves_solvent by simp
next
  case (v6_swp2 u t w e e') thus ?case using sweep_preserves_solvent by simp
next
  case (v6_swpTY e u q v w e') thus ?case using swapTY_preserves_solvent by simp
qed

subsection \<open>Corollaries\<close>

text \<open>No bank run: every credit is simultaneously payable -- the sum
of all credits of a token never exceeds what the contract holds.\<close>

theorem full_backing:
  assumes r: "v6_reachable e"
  shows "\<forall>t. sum (\<lambda>u. cr e u t) (hs e) \<le> hd e t"
proof (intro allI)
  fix t
  from r have sol: "solvent e" using v6_reachable_solvent by simp
  then have b: "hd e t = mk e t + sum (\<lambda>u. cr e u t) (hs e)"
    and m: "0 \<le> mk e t" unfolding solvent_def by auto
  from b m show "sum (\<lambda>u. cr e u t) (hs e) \<le> hd e t" by linarith
qed

text \<open>Failed withdrawal is a net no-op (composition wd \<then> wdfail).\<close>

theorem wdfail_noop:
  assumes wd: "v6_wd_rel u t a e e1" and wf: "v6_wdfail_rel u t a e1 e2"
  shows "cr e2 = cr e \<and> hd e2 = hd e \<and> mk e2 = mk e \<and> pl e2 = pl e
       \<and> infl e2 = infl e \<and> outfl e2 = outfl e"
proof -
  from wd have w1: "0 < a"
    and wcr: "cr e1 = (cr e)(u := (cr e u)(t := cr e u t - a))"
    and whd: "hd e1 = (hd e)(t := hd e t - a)"
    and wout: "outfl e1 = (outfl e)(t := outfl e t + a)"
    and wmk: "mk e1 = mk e" and wpl: "pl e1 = pl e"
    and win: "infl e1 = infl e" unfolding v6_wd_rel_def by auto
  from wf have fcr: "cr e2 = (cr e1)(u := (cr e1 u)(t := cr e1 u t + a))"
    and fhd: "hd e2 = (hd e1)(t := hd e1 t + a)"
    and fout: "outfl e2 = (outfl e1)(t := outfl e1 t - a)"
    and fmk: "mk e2 = mk e1" and fpl: "pl e2 = pl e1"
    and fin2: "infl e2 = infl e1" unfolding v6_wdfail_rel_def by auto
  have cr_eq: "cr e2 = cr e"
  proof (rule ext, rule ext)
    fix x t' show "cr e2 x t' = cr e x t'"
      using wcr fcr by (cases "x = u"; cases "t' = t") auto
  qed
  have hd_eq: "hd e2 = hd e"
  proof (rule ext)
    fix t' show "hd e2 t' = hd e t'"
      using whd fhd by (cases "t' = t") auto
  qed
  have out_eq: "outfl e2 = outfl e"
  proof (rule ext)
    fix t' show "outfl e2 t' = outfl e t'"
      using wout fout by (cases "t' = t") auto
  qed
  show ?thesis
    using cr_eq hd_eq out_eq fmk fpl fin2 wmk wpl win by simp
qed

text \<open>Kernel composition: the pool component stays in the AFP sense.\<close>

theorem v6_pool_reachable:
  assumes "v6_reachable e"
  shows "reachable (fst (pl e), snd (pl e))"
  using assms
proof (induction rule: v6_reachable.induct)
  case (v6_init e) thus ?case unfolding solvent_def
    by (metis reachable.init surjective_pairing)
next
  case (v6_dep u t a e e') thus ?case unfolding v6_dep_rel_def by simp
next
  case (v6_wd u t a e e') thus ?case unfolding v6_wd_rel_def by simp
next
  case (v6_wdf u t a e e') thus ?case unfolding v6_wdfail_rel_def by simp
next
  case (v6_swp e u v q e')
  hence k: "swap_rel v (fst (pl e)) (snd (pl e)) (fst (pl e')) (snd (pl e'))"
    and R: "reachable (fst (pl e), snd (pl e))"
    unfolding v6_swap_rel_def by auto
  from reachable.sstep[OF R k] show ?case by simp
next
  case (v6_mnt e u d a b dx dy e')
  hence krel: "mint_rel d a b (fst (pl e), snd (pl e)) (fst (pl e'), snd (pl e'))"
    and R: "reachable (fst (pl e), snd (pl e))"
    unfolding v6_mint_rel_def by auto
  from reachable.mstep[OF R krel] show ?case by simp
next
  case (v6_brn e u d a b dx dy e')
  hence krel: "burn_rel d a b (fst (pl e), snd (pl e)) (fst (pl e'), snd (pl e'))"
    and R: "reachable (fst (pl e), snd (pl e))"
    unfolding v6_burn_rel_def by auto
  from reachable.bstep[OF R krel] show ?case by simp
next
  case (v6_swp2 u t w e e') thus ?case unfolding v6_sweep_rel_def by simp
next
  case (v6_swpTY e u q v w e')
  hence k: "swap_rel w (fst (pl e)) (snd (pl e)) (fst (pl e')) (snd (pl e'))"
    and R: "reachable (fst (pl e), snd (pl e))"
    unfolding v6_swap_rel_TY_def by auto
  from reachable.sstep[OF R k] show ?case by simp
qed

subsection \<open>O2: collateral transfer (ledger layer)\<close>

text \<open>
The debit the adapter applies to the user is exactly the credit the
market account receives: tokens never leave the contract on a mint and
never enter on a burn. The tighter (dx,dy)-vs-(d,a,b) bounds live at the
ADAPTER, where the kernel quote is computed; what solvency needs from
this layer is only that the transfer is lossless, and that the claims
identity is invariant across the event.
\<close>

lemma mint_transfer:
  assumes s: "v6_mint_rel u d a b dx dy e e'"
  shows "mk e' TX = mk e TX + dx" and "mk e' TY = mk e TY + dy"
    and "cr e' u TX = cr e u TX - dx" and "cr e' u TY = cr e u TY - dy"
    and "hd e' = hd e"
  using s by (auto simp: v6_mint_rel_def cr_set_def)

lemma burn_transfer:
  assumes s: "v6_burn_rel u d a b dx dy e e'"
  shows "mk e' TX = mk e TX - dx" and "mk e' TY = mk e TY - dy"
    and "cr e' u TX = cr e u TX + dx" and "cr e' u TY = cr e u TY + dy"
    and "hd e' = hd e"
  using s by (auto simp: v6_burn_rel_def cr_set_def)

lemma mint_claims_neutral:
  assumes r: "solvent e" and s: "v6_mint_rel u d a b dx dy e e'"
  shows "mk e' t + sum (\<lambda>x. cr e' x t) (hs e')
       = mk e t + sum (\<lambda>x. cr e x t) (hs e)"
proof -
  from mint_preserves_solvent[OF r s] have
    b: "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
    unfolding solvent_def by auto
  from r have b0: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    unfolding solvent_def by auto
  from s have hde: "hd e' = hd e" by (auto simp: v6_mint_rel_def)
  from b[of t] b0[of t] hde show ?thesis by simp
qed

lemma burn_claims_neutral:
  assumes r: "solvent e" and s: "v6_burn_rel u d a b dx dy e e'"
  shows "mk e' t + sum (\<lambda>x. cr e' x t) (hs e')
       = mk e t + sum (\<lambda>x. cr e x t) (hs e)"
proof -
  from burn_preserves_solvent[OF r s] have
    b: "\<And>t'. hd e' t' = mk e' t' + sum (\<lambda>x. cr e' x t') (hs e')"
    unfolding solvent_def by auto
  from r have b0: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    unfolding solvent_def by auto
  from s have hde: "hd e' = hd e" by (auto simp: v6_burn_rel_def)
  from b[of t] b0[of t] hde show ?thesis by simp
qed

subsection \<open>O4: holder-set normal form\<close>

text \<open>
Credits are zero outside the holder set (the \<open>zo\<close> invariant), so
shrinking \<open>hs\<close> to the exact support of \<open>cr\<close> changes no sum and no
invariant: the canonical holder set is recoverable at any time. This
closes the zero-credit removal bookkeeping.
\<close>

lemma hs_support_normal:
  assumes r: "solvent e"
  shows "solvent (e\<lparr>hs := {x. cr e x TX \<noteq> 0 \<or> cr e x TY \<noteq> 0}\<rparr>)"
proof -
  let ?S = "{x. cr e x TX \<noteq> 0 \<or> cr e x TY \<noteq> 0}"
  from r have fin: "finite (hs e)"
    and zo: "\<And>x t'. x \<notin> hs e \<Longrightarrow> cr e x t' = 0"
    and nn: "\<And>x t'. 0 \<le> cr e x t'"
    and mkn: "\<And>t'. 0 \<le> mk e t'"
    and bal: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') (hs e)"
    and flw: "\<And>t'. hd e t' = infl e t' - outfl e t'"
    and cs: "clmm_state (fst (pl e)) (snd (pl e))"
    unfolding solvent_def by auto
  have sub: "?S \<subseteq> hs e"
  proof
    fix x assume "x \<in> ?S"
    then have ne: "cr e x TX \<noteq> 0 \<or> cr e x TY \<noteq> 0" by simp
    show "x \<in> hs e" using ne zo[of x TX] zo[of x TY]
      by (cases "x \<in> hs e") auto
  qed
  have finS: "finite ?S" using finite_subset[OF sub fin] .
  have zero_off: "\<And>x. x \<notin> ?S \<Longrightarrow> cr e x TX = 0 \<and> cr e x TY = 0" by simp
  have sums: "\<And>t. t = TX \<or> t = TY \<Longrightarrow>
      sum (\<lambda>x. cr e x t) ?S = sum (\<lambda>x. cr e x t) (hs e)"
  proof -
    fix t assume tE: "t = TX \<or> t = TY"
    have zdiff: "sum (\<lambda>x. cr e x t) (hs e - ?S) = 0"
      using tE zero_off by (auto intro: sum.neutral)
    have "sum (\<lambda>x. cr e x t) (hs e) - sum (\<lambda>x. cr e x t) ?S
        = sum (\<lambda>x. cr e x t) (hs e - ?S)"
      using sum_diff[OF fin sub, of "\<lambda>x. cr e x t"] by simp
    with zdiff show "sum (\<lambda>x. cr e x t) ?S = sum (\<lambda>x. cr e x t) (hs e)" by simp
  qed
  have zoS: "\<And>x t'. x \<notin> ?S \<Longrightarrow> cr e x t' = 0"
  proof -
    fix x t' assume xS: "x \<notin> ?S"
    then have zxy: "cr e x TX = 0 \<and> cr e x TY = 0" by simp
    then show "cr e x t' = 0" by (cases "t'") auto
  qed
  have sumsTX: "sum (\<lambda>x. cr e x TX) (hs e) = sum (\<lambda>x. cr e x TX) ?S"
    using sums[of TX] by simp
  have sumsTY: "sum (\<lambda>x. cr e x TY) (hs e) = sum (\<lambda>x. cr e x TY) ?S"
    using sums[of TY] by simp
  have balS: "\<And>t'. hd e t' = mk e t' + sum (\<lambda>x. cr e x t') ?S"
  proof -
    fix t'
    have bTX: "hd e TX = mk e TX + sum (\<lambda>x. cr e x TX) ?S"
      using bal[of TX] sumsTX by simp
    have bTY: "hd e TY = mk e TY + sum (\<lambda>x. cr e x TY) ?S"
      using bal[of TY] sumsTY by simp
    show "hd e t' = mk e t' + sum (\<lambda>x. cr e x t') ?S"
      using bTX bTY by (cases "t'") auto
  qed
  let ?e2 = "e\<lparr>hs := ?S\<rparr>"
  have eq_hs: "hs ?e2 = ?S" by simp
  have eq_cr: "cr ?e2 = cr e" by simp
  have eq_hd: "hd ?e2 = hd e" by simp
  have eq_mk: "mk ?e2 = mk e" by simp
  have eq_in: "infl ?e2 = infl e" by simp
  have eq_out: "outfl ?e2 = outfl e" by simp
  have eq_pl: "pl ?e2 = pl e" by simp
  show ?thesis unfolding solvent_def
  proof (intro conjI allI impI)
    show "finite (hs ?e2)" using finS eq_hs by metis
  next
    fix u t assume "u \<notin> hs ?e2"
    then have uS: "u \<notin> ?S" using eq_hs by metis
    then show "cr ?e2 u t = 0" using zoS eq_cr by metis
  next
    fix u t show "0 \<le> cr ?e2 u t" using nn eq_cr by metis
  next
    fix t show "0 \<le> mk ?e2 t" using mkn eq_mk by metis
  next
    fix t
    have hsum: "sum (\<lambda>u. cr ?e2 u t) (hs ?e2) = sum (\<lambda>u. cr e u t) ?S"
      unfolding eq_hs eq_cr by (rule refl)
    show "hd ?e2 t = mk ?e2 t + sum (\<lambda>u. cr ?e2 u t) (hs ?e2)"
      using balS[of t] eq_hd eq_mk hsum by metis
  next
    fix t show "hd ?e2 t = infl ?e2 t - outfl ?e2 t" using flw eq_hd eq_in eq_out by metis
  next
    show "clmm_state (fst (pl ?e2)) (snd (pl ?e2))" using cs eq_pl by metis
  qed
qed

subsection \<open>Open obligations\<close>

text \<open>
\begin{itemize}
  \item O1: DONE 2026-10-21 -- all sorries discharged (sum bookkeeping
        + kernel preservation; full_backing is one simp after solvent).
  \item O2: DONE 2026-10-21 (ledger layer) -- mint/burn transfer
        lemmas + claims-neutrality; the (dx,dy)-vs-(d,a,b) bounds stay
        at the adapter (out of scope here by design).
  \item O3: DONE 2026-10-21 -- v6_swap_rel_TY (negative displacement)
        + swapTY_preserves_solvent + v6_swpTY constructor.
  \item O4: DONE 2026-10-21 -- hs_support_normal: the holder set may
        be canonicalised to the support of cr at any time.
\end{itemize}
\<close>

end
