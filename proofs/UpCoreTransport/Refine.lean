-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Invariant

/-!
# The lease table refines the specification's slot pool

`UPProtocol.Transport.ZeroCopy.Pool` is the specification's custody model for one zero-copy route.
`PoolRel t p` relates a lease table to such a pool cell by cell. A Rust slot counts its generation
when it is given back and the specification when it is granted, so a slot that somebody holds has the
specification's generation one ahead. The specification keeps the unbounded epoch. Rust stores the low word
and consumes the unique local capability before any reuse, including a full word wrap.

| Rust | Specification |
|---|---|
| `LeaseTable::new`, `free_slots`, `state` | `initial`, `freeCount`, `available` |
| `LeaseTable::reserve`, and `reserve` of the zero-copy core | `grant` |
| `LeaseTable::reserved` | `lookup` |
| `LeaseTable::abort`, and a commit on a closed route | `giveBack`, `submit` |
| `LeaseTable::commit` | `record`, for the length |
| `LeaseTable::release` | `reclaim` |
| `LeaseTable::take_ready` | `takeNext` |
| `close_route`, repeated | `unknown` |

Open submission checks the prepared endpoints as well as the frame and sample.
Fan-out beyond the local recipient is covered by differential vectors.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Transport
open UpCoreStatusHex

namespace UpCoreTransport

/-! ## The relation -/

/-- One Rust cell and one specification cell in the same custody state. -/
def CellRel (c : lease.Cell) (z : ZeroCopy.Cell) : Prop :=
  match c.state with
  | .Free => z.generation % cycleSize = c.generation.val ∧ z.owner = .free
  | .Reserved => (0 < z.generation ∧ (z.generation - 1) % cycleSize = c.generation.val) ∧
      ∃ w, z.owner = .writer w ∧ w.requested = c.capacity.val
  | _ => (0 < z.generation ∧ (z.generation - 1) % cycleSize = c.generation.val) ∧ ∃ m, z.owner = .shared m

/-- A lease table and a pool in the same custody state, slot by slot. -/
def PoolRel {N : Usize} (t : lease.LeaseTable N) (p : ZeroCopy.Pool) : Prop :=
  List.Forall₂ CellRel t.cells.val p.cells

/-- Recover the high part of the current tenure from the related specification pool.
Only live local capabilities can use this translation. A consumed capability cannot be
recreated from public fields. -/
def epoch (p : ZeroCopy.Pool) (i : Nat) : Nat :=
  ((p.cells[i]?.map ZeroCopy.Cell.generation).getD 0 - 1) / cycleSize

def keyOf (h : Transport.Handle) (slot : U32) (g : U64) (high : Nat := 0) : Transport.Key :=
  ⟨h.route.number, slot.val, g.val + cycleSize * high + 1⟩

def poolKey (h : Transport.Handle) (p : ZeroCopy.Pool) (slot : U32) (g : U64) : Transport.Key :=
  keyOf h slot g (epoch p slot.val)

theorem tenure_eq (n : Nat) (g : U64) :
    n = g.val + cycleSize * ((n - 1) / cycleSize) + 1 ↔
      0 < n ∧ (n - 1) % cycleSize = g.val := by
  have := Nat.mod_add_div (n - 1) cycleSize
  omega

/-- The pool belongs to this handle, on a zero-copy route. -/
def Bound (h : Transport.Handle) (p : ZeroCopy.Pool) : Prop :=
  h.route.storage = .zeroCopy ∧ p.bound = (h.route, h.capability)

theorem forall2_get {α β} {R : α → β → Prop} : ∀ {l : List α} {l' : List β}, List.Forall₂ R l l' →
    ∀ {i : Nat} {a : α}, l[i]? = some a → ∃ b, l'[i]? = some b ∧ R a b
  | _, _, .nil, i, a, h => by simp at h
  | _, _, .cons hab ht, 0, a, h => by simp at h; subst h; exact ⟨_, rfl, hab⟩
  | _, _, .cons hab ht, i + 1, a, h => by
    simp only [List.getElem?_cons_succ] at h ⊢; exact forall2_get ht h

theorem forall2_get_none {α β} {R : α → β → Prop} {l : List α} {l' : List β}
    (h : List.Forall₂ R l l') {i : Nat} (hn : l[i]? = none) : l'[i]? = none := by
  rw [List.getElem?_eq_none_iff] at hn ⊢; rw [← h.length_eq]; exact hn

theorem forall2_set {α β} {R : α → β → Prop} : ∀ {l : List α} {l' : List β}, List.Forall₂ R l l' →
    ∀ (i : Nat) {a : α} {b : β}, R a b → List.Forall₂ R (l.set i a) (l'.set i b)
  | _, _, .nil, _, _, _, _ => by simp
  | _, _, .cons _ ht, 0, _, _, hab => .cons hab ht
  | _, _, .cons h ht, i + 1, _, _, hab => .cons h (forall2_set ht i hab)

theorem available_iff {c : lease.Cell} {z : ZeroCopy.Cell} (h : CellRel c z) :
    ZeroCopy.available z = decide (c.state = .Free) := by
  unfold ZeroCopy.available
  unfold CellRel at h
  cases hs : c.state <;> rw [hs] at h <;> dsimp only at h
  · simp [h.2]
  · obtain ⟨-, w, hw, -⟩ := h; simp [hw]
  all_goals obtain ⟨-, m, hm⟩ := h; simp [hm]

/-- `find?` over the indexed cells is the first available cell. -/
theorem find_available : ∀ (l : List ZeroCopy.Cell) (n : Nat),
    match (l.zipIdx n).find? (fun x => ZeroCopy.available x.1) with
    | some (z, j) => n ≤ j ∧ l[j - n]? = some z ∧ ZeroCopy.available z = true ∧
        ∀ k y, k < j - n → l[k]? = some y → ZeroCopy.available y = false
    | none => ∀ y ∈ l, ZeroCopy.available y = false
  | [], n => by simp
  | x :: l, n => by
    simp only [List.zipIdx_cons, List.find?_cons]
    cases hx : ZeroCopy.available x with
    | true => simp [hx]
    | false =>
      have ih := find_available l (n + 1)
      dsimp only
      split at ih
      · rename_i z j hf
        rw [hf]; dsimp only
        obtain ⟨h1, h2, h3, h4⟩ := ih
        refine ⟨by omega, ?_, h3, ?_⟩
        · rw [show j - n = (j - (n + 1)) + 1 by omega, List.getElem?_cons_succ]; exact h2
        · intro k y hk hy
          cases k with
          | zero => simp at hy; subst hy; exact hx
          | succ k => exact h4 k y (by omega) (by simpa using hy)
      · rename_i hf
        rw [hf]; dsimp only
        intro y hy
        rcases List.mem_cons.mp hy with rfl | hy
        · exact hx
        · exact ih y hy

/-! ## Construction and queries -/

/-- A new table is the specification's new pool with as many slots. -/
theorem new_refines_initial (N : Usize) (o : frame.TransportOrigin) (h : Transport.Handle)
    (hs : h.route.storage = .zeroCopy) (hn : h.route.slots = N.val) :
    ∃ t p, lease.LeaseTable.impl.new N o = ok t ∧ ZeroCopy.initial h = some p ∧ PoolRel t p ∧
      Bound h p ∧ p.port.closed = false := by
  obtain ⟨t, ht, -, -, hc, -⟩ := new_spec N o
  refine ⟨t, _, ht, by simp [ZeroCopy.initial, hs]; rfl, ?_, ⟨hs, rfl⟩, rfl⟩
  unfold PoolRel
  rw [hc, hn]
  generalize N.val = n
  induction n with
  | zero => simp
  | succ n ih =>
    simp only [List.replicate_succ]
    exact .cons ⟨rfl, rfl⟩ ih

/-- `free_slots` is the specification's count of free slots. -/
theorem free_slots_refines {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    {h : Transport.Handle} (hr : PoolRel t p) (hb : Bound h p) :
    ∃ n, lease.LeaseTable.impl.free_slots t = ok n ∧ n.val = ZeroCopy.freeCount h p := by
  obtain ⟨n, hn, hv⟩ := free_slots_spec t
  refine ⟨n, hn, ?_⟩
  rw [hv]
  simp only [ZeroCopy.freeCount, hb.2, beq_self_eq_true, ↓reduceIte, freeCount]
  unfold PoolRel at hr
  revert hr
  generalize t.cells.val = l; generalize p.cells = l'
  intro hr
  induction hr with
  | nil => rfl
  | cons hab _ ih =>
    simp only [List.countP_cons, List.filter_cons, available_iff hab, ih]
    split_ifs <;> simp

/-- `state` reports `Free` exactly for the slots that the specification calls available. -/
theorem state_refines {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool} (hr : PoolRel t p)
    (slot : Usize) :
    ∃ s, lease.LeaseTable.impl.state t slot = ok s ∧
      s.map (fun s => decide (s = .Free)) = (p.cells[slot.val]?).map ZeroCopy.available := by
  refine ⟨_, state_spec t slot, ?_⟩
  cases hc : t.cells.val[slot.val]? with
  | none => rw [forall2_get_none hr hc]; rfl
  | some c =>
    obtain ⟨z, hz, hrel⟩ := forall2_get hr hc
    rw [hz]; simp only [Option.map_some, available_iff hrel]

/-! ## Reserving -/

/-- **`reserve` is `grant`.** For a length that the route allows, both take the same first free slot
at the same generation, or both refuse with `ResourceExhausted`. -/
theorem reserve_refines_grant {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    {h : Transport.Handle} (hr : PoolRel t p) (hb : Bound h p) (hopen : p.port.closed = false)
    (hN : N.val ≤ 4294967295) (route : frame.RouteHandle) (cap : U32)
    (hcap : cap.val ≤ h.route.maxBytes) (attrs : Transport.Message) :
    ∃ r t', lease.LeaseTable.impl.reserve t route cap = ok (r, t') ∧
      match r with
      | .Ok res => ∃ p', ZeroCopy.grant h p cap.val attrs = .ok (poolKey h p' res.slot res.generation, p') ∧
          PoolRel t' p' ∧ Bound h p' ∧ p'.port = p.port
      | .Err e => t' = t ∧ e = codeOf .ResourceExhausted ∧
          ZeroCopy.grant h p cap.val attrs = .error (absUCode .ResourceExhausted) := by
  obtain ⟨r, t', hres, hp⟩ := reserve_spec t route cap
  refine ⟨r, t', hres, ?_⟩
  have hfind := find_available p.cells 0
  have hgate : (p.port.closed || h.route.storage != .zeroCopy ||
      p.bound != (h.route, h.capability)) = false := by simp [hopen, hb.1, hb.2]
  unfold ZeroCopy.grant
  simp only [hgate, Bool.false_eq_true, ↓reduceIte, show ¬ cap.val > h.route.maxBytes by omega]
  cases r with
  | Err e =>
    obtain ⟨rfl, ⟨rfl, hfree⟩ | ⟨-, hbig⟩⟩ := hp
    swap
    · omega
    refine ⟨rfl, rfl, ?_⟩
    cases hf : p.cells.zipIdx.find? (fun x => ZeroCopy.available x.1) with
    | none => rfl
    | some x =>
      exfalso
      rcases x with ⟨z, j⟩
      rw [hf] at hfind
      obtain ⟨-, hz, hav, -⟩ := hfind
      simp only [Nat.sub_zero] at hz
      cases hc : t'.cells.val[j]? with
      | none => rw [forall2_get_none hr hc] at hz; cases hz
      | some c =>
        obtain ⟨z2, hz2, hrel⟩ := forall2_get hr hc
        rw [hz] at hz2; cases hz2
        rw [available_iff hrel] at hav
        exact hfree j c hc (by simpa using hav)
  | Ok res =>
    obtain ⟨c, hc, hfree, hfirst, -, hgen, -, -, hcells, -, -⟩ := hp
    obtain ⟨z, hz, hrel⟩ := forall2_get hr hc
    have hzfree : ZeroCopy.available z = true := by rw [available_iff hrel, hfree]; rfl
    have hsome : p.cells.zipIdx.find? (fun x => ZeroCopy.available x.1) = some (z, res.slot.val) := by
      cases hf : p.cells.zipIdx.find? (fun x => ZeroCopy.available x.1) with
      | none =>
        rw [hf] at hfind
        have := hfind z (List.mem_of_getElem? hz); rw [hzfree] at this; cases this
      | some x =>
        rcases x with ⟨z2, j⟩
        rw [hf] at hfind
        obtain ⟨-, hz2, hav, hbefore⟩ := hfind
        simp only [Nat.sub_zero] at hz2 hbefore
        rcases Nat.lt_trichotomy j res.slot.val with hlt | heq | hgt
        · exfalso
          cases hcj : t.cells.val[j]? with
          | none => rw [forall2_get_none hr hcj] at hz2; cases hz2
          | some cj =>
            obtain ⟨z3, hz3, hrel3⟩ := forall2_get hr hcj
            rw [hz2] at hz3; cases hz3
            rw [available_iff hrel3] at hav
            exact hfirst j cj hlt hcj (by simpa using hav)
        · subst heq; rw [hz] at hz2; cases hz2; rfl
        · exfalso; have := hbefore _ z hgt hz; rw [hzfree] at this; cases this
    rw [hsome]
    have hzg : z.generation % cycleSize = c.generation.val := by
      unfold CellRel at hrel; rw [hfree] at hrel; exact hrel.1
    refine ⟨{ p with cells := p.cells.set res.slot.val ⟨z.generation + 1, .writer
      { requested := cap.val, extent := h.route.maxBytes,
        sample := { message := { attrs with payload := none }, owned := some h.route.maxBytes } }⟩ },
      ?_, ?_, ⟨hb.1, hb.2⟩, rfl⟩
    · simp only [poolKey, keyOf, epoch, List.getElem?_set_self (getElem?_lt hz),
        Option.map_some, Option.getD_some, Nat.add_sub_cancel, hgen, ← hzg, Nat.mod_add_div]
      rfl
    · unfold PoolRel
      rw [hcells]
      refine forall2_set hr _ ?_
      simp only [CellRel, reservedCell, Nat.add_sub_cancel]
      exact ⟨⟨by omega, hzg⟩, _, rfl, rfl⟩

/-! ## Tokens -/

theorem lookup_eq {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool} {h : Transport.Handle}
    (hr : PoolRel t p) (hb : Bound h p) (slot : U32) (g : U64) :
    ZeroCopy.lookup h p (poolKey h p slot g) =
      match t.cells.val[slot.val]? with
      | none => none
      | some _ => match p.cells[slot.val]? with
        | none => none
        | some z => if 0 < z.generation ∧ (z.generation - 1) % cycleSize = g.val then some z.owner else none := by
  unfold ZeroCopy.lookup poolKey keyOf epoch
  simp only [hb.2, beq_self_eq_true, Bool.and_self, guard_true, Option.pure_def, Option.bind_eq_bind,
    Option.bind_some]
  cases hc : t.cells.val[slot.val]? with
  | none => rw [forall2_get_none hr hc]; rfl
  | some c =>
    obtain ⟨z, hz, -⟩ := forall2_get hr hc
    rw [hz]
    simp only [Option.map_some, Option.getD_some, Option.bind_some, guard, beq_iff_eq, tenure_eq]
    split <;> rfl

/-- Lookup alone checks the spec key. The Rust capacity is an extra condition on the writer. -/
def CheckedWriter (h : Transport.Handle) (p : ZeroCopy.Pool) (res : lease.TxReservation)
    (w : ZeroCopy.Slot) : Prop :=
  ZeroCopy.lookup h p (poolKey h p res.slot res.generation) = some (.writer w) ∧
    w.requested = res.capacity.val ∧ res.is_local = true

theorem raw_writer {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    {h : Transport.Handle} (hr : PoolRel t p) (hb : Bound h p) (res : lease.TxReservation)
    (ho : res.origin = t.origin) (own : res.is_local = true) :
    match liveCell t res.is_local res.origin res.slot.val res.generation .Reserved with
    | some c => ∃ w, ZeroCopy.lookup h p (poolKey h p res.slot res.generation) = some (.writer w) ∧
          w.requested = c.capacity.val
    | none => ∀ w, ZeroCopy.lookup h p (poolKey h p res.slot res.generation) ≠ some (.writer w) := by
  rw [lookup_eq hr hb]
  unfold liveCell
  simp only [own, ho, and_self, ↓reduceIte]
  cases hc : t.cells.val[res.slot.val]? with
  | none => exact fun w hh => by cases hh
  | some c =>
    obtain ⟨z, hz, hrel⟩ := forall2_get hr hc
    rw [hz]; dsimp only
    by_cases hl : c.state = .Reserved ∧ c.generation = res.generation
    · rw [ite_eq_left hl]; dsimp only
      unfold CellRel at hrel; rw [hl.1] at hrel
      obtain ⟨hg, w, hw, hreq⟩ := hrel
      exact ⟨w, by rw [ite_eq_left (by rw [← hl.2]; exact hg), hw], hreq⟩
    · rw [ite_eq_right hl]; dsimp only
      refine fun w hh => hl ?_
      split_ifs at hh with hg
      simp only [Option.some.injEq] at hh
      unfold CellRel at hrel
      cases hs : c.state <;> rw [hs] at hrel <;> dsimp only at hrel
      · rw [hrel.2] at hh; cases hh
      · exact ⟨rfl, UScalar.eq_of_val_eq (hrel.1.2.symm.trans hg.2)⟩
      all_goals obtain ⟨-, m, hm⟩ := hrel; rw [hm] at hh; cases hh

/-- A rejected capacity can still name a real writer. It cannot authorize a transition. -/
theorem reserved_refines_lookup {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    {h : Transport.Handle} (hr : PoolRel t p) (hb : Bound h p) (res : lease.TxReservation)
    (ho : res.origin = t.origin) :
    ∃ r, lease.LeaseTable.impl.reserved t res = ok r ∧
      match r with
      | .Ok found => ∃ w, ZeroCopy.lookup h p (poolKey h p res.slot res.generation) = some (.writer w) ∧
          w.requested = found.2.val ∧ CheckedWriter h p res w
      | .Err e => e = codeOf .FailedPrecondition ∧ ∀ w, ¬ CheckedWriter h p res w := by
  refine ⟨_, reserved_spec t res, ?_⟩
  by_cases own : res.is_local = true
  swap
  · simp [liveTx, liveCell, own, CheckedWriter]
  have raw := raw_writer hr hb res ho own
  unfold liveTx
  cases hl : liveCell t res.is_local res.origin res.slot.val res.generation .Reserved with
  | none =>
    rw [hl] at raw
    exact ⟨rfl, fun w hw => raw w hw.1⟩
  | some c =>
    rw [hl] at raw
    obtain ⟨w,hw,hlen⟩ := raw
    dsimp only
    by_cases hcap : res.capacity = c.capacity
    · rw [ite_eq_left hcap]
      exact ⟨w,hw,hlen,hw,by rw [hcap,hlen],own⟩
    · rw [ite_eq_right hcap]
      refine ⟨rfl, ?_⟩
      intro other witness
      obtain ⟨same,req,-⟩ := witness
      rw [hw] at same
      cases same
      exact hcap (UScalar.eq_of_val_eq (req.symm.trans hlen))

/-- Only a checked writer may invoke the underlying grant transition. -/
noncomputable def checkedGiveBack (h : Transport.Handle) (p : ZeroCopy.Pool)
    (res : lease.TxReservation) : ZeroCopy.Pool := by
  classical
  exact if ∃ w, CheckedWriter h p res w then
    (ZeroCopy.giveBack h p (poolKey h p res.slot res.generation)).getD p else p

theorem unchecked_preserves_pool (h : Transport.Handle) (p : ZeroCopy.Pool)
    (res : lease.TxReservation) (bad : ∀ w, ¬ CheckedWriter h p res w) :
    checkedGiveBack h p res = p := by
  classical
  simp [checkedGiveBack, not_exists.mpr bad]

/-- **`abort` is `giveBack`.** Both succeed for exactly the live tokens. Afterwards the states are
related again at every generation, including the wrap from the last word to zero. -/
theorem abort_refines_giveBack {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    {h : Transport.Handle} (hr : PoolRel t p) (hb : Bound h p) (res : lease.TxReservation)
    (ho : res.origin = t.origin) :
    ∃ r t', lease.LeaseTable.impl.abort t res = ok (r, t') ∧
      match r with
      | .Ok _ => ∃ p', ZeroCopy.giveBack h p (poolKey h p res.slot res.generation) = some p' ∧
          Bound h p' ∧ p'.port = p.port ∧ PoolRel t' p'
      | .Err e => e = rejectTx t.origin res ∧ t' = t ∧
          (∀ w, ¬ CheckedWriter h p res w) ∧ checkedGiveBack h p res = p := by
  obtain ⟨r, t', hab, hp⟩ := abort_spec t res
  refine ⟨r, t', hab, ?_⟩
  obtain ⟨q, hq, hlk⟩ := reserved_refines_lookup hr hb res ho
  rw [reserved_spec] at hq
  cases hl : liveTx t res with
  | none =>
    rw [hl] at hp hq; obtain ⟨rfl, rfl⟩ := hp
    simp only [ok.injEq] at hq; subst hq
    exact ⟨rfl, rfl, hlk.2, unchecked_preserves_pool h p res hlk.2⟩
  | some c =>
    rw [hl] at hp hq; obtain ⟨rfl, c', hrc, hcells, -⟩ := hp
    simp only [ok.injEq] at hq; subst hq
    obtain ⟨w, hw, -⟩ := hlk
    unfold ZeroCopy.giveBack
    rw [hw]
    refine ⟨_, rfl, ⟨hb.1, hb.2⟩, rfl, ?_⟩
    obtain ⟨-, hc, hs, hgen⟩ := liveCell_some (liveTx_some hl).1
    obtain ⟨z, hz, hrel⟩ := forall2_get hr hc
    unfold CellRel at hrel; rw [hs] at hrel
    unfold PoolRel
    rw [hcells]
    refine forall2_set hr _ ?_
    obtain ⟨-, -, -, -, hs', hg2⟩ := hrc
    unfold CellRel; rw [hs']
    refine ⟨?_, rfl⟩
    have ht := (tenure_eq z.generation res.generation).mpr ⟨hrel.1.1, hrel.1.2.trans (congrArg _ hgen)⟩
    simp only [poolKey, keyOf, epoch, hz, Option.map_some, Option.getD_some, ← ht, hg2]
    rw [← hrel.1.2, Nat.mod_add_mod, Nat.sub_add_cancel hrel.1.1]

/-- A successful give-back followed by a permitted grant. The released cell is a
witness of availability even if its physical generation just wrapped. -/
theorem give_back_then_grant {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    {h : Transport.Handle} (hr : PoolRel t p) (hb : Bound h p) (hopen : p.port.closed = false)
    (hN : N.val ≤ 4294967295) (route : frame.RouteHandle) (cap : U32)
    (fits : cap.val ≤ h.route.maxBytes) (attrs : Transport.Message)
    (res : lease.TxReservation) {c : lease.Cell} (live : liveTx t res = some c) :
    ∃ t1 p1 next t2 p2, lease.LeaseTable.impl.abort t res = ok (.Ok (), t1) ∧
      ZeroCopy.giveBack h p (poolKey h p res.slot res.generation) = some p1 ∧ PoolRel t1 p1 ∧
      lease.LeaseTable.impl.reserve t1 route cap = ok (.Ok next, t2) ∧
      ZeroCopy.grant h p1 cap.val attrs = .ok (poolKey h p2 next.slot next.generation, p2) ∧
      PoolRel t2 p2 := by
  obtain ⟨ho,hc,-,-⟩ := liveCell_some (liveTx_some live).1
  obtain ⟨r,t1,hab,hp⟩ := abort_spec t res
  rw [live] at hp
  obtain ⟨rfl,d,hd,hcells,-⟩ := hp
  obtain ⟨q,t',hab',post⟩ := abort_refines_giveBack hr hb res ho
  rw [hab] at hab'; simp only [ok.injEq, Prod.mk.injEq] at hab'; obtain ⟨rfl,rfl⟩ := hab'
  obtain ⟨p1,hgb,b,port,rel⟩ := post
  obtain ⟨q,t2,hres,hg⟩ := reserve_refines_grant rel b (by rw [port]; exact hopen) hN route cap fits attrs
  cases q with
  | Ok next =>
    obtain ⟨p2,hgrant,rel2,-⟩ := hg
    exact ⟨t1,p1,next,t2,p2,hab,hgb,rel,hres,hgrant,rel2⟩
  | Err _ =>
    obtain ⟨r,t'',hres',post⟩ := reserve_spec t1 route cap
    rw [hres] at hres'; simp only [ok.injEq, Prod.mk.injEq] at hres'; obtain ⟨rfl,rfl⟩ := hres'
    obtain ⟨-, ⟨-,none⟩ | ⟨-,big⟩⟩ := post
    · exact absurd hd.2.2.2.2.1 (none res.slot.val d (by rw [hcells]; exact List.getElem?_set_self (getElem?_lt hc)))
    · omega

/-- **`commit` checks the length as `record` does.** For a slot whose writable extent is the reserved
length, `commit` answers `InvalidArgument` exactly when the specification's setter does. -/
theorem commit_refines_record {N : Usize} (t : lease.LeaseTable N) (res : lease.TxReservation) (len : U32)
    {c : lease.Cell} (hl : liveTx t res = some c)
    (w : ZeroCopy.Slot) (hw : w.extent = c.capacity.val) (requested : w.requested = res.capacity.val) (hc : w.sample.consumed = []) :
    ∃ r t', lease.LeaseTable.impl.commit t res len = ok (r, t') ∧
      w.requested = c.capacity.val ∧
      (r = .Err (notExposed (codeOf .InvalidArgument)) ↔ (ZeroCopy.record w (some len.val)).1 = .invalidArgument) ∧
      (r = .Ok () → ZeroCopy.record w (some len.val) = (.ok, { w with length := some len.val })) := by
  obtain ⟨r, t', h, hp⟩ := commit_spec t res len
  refine ⟨r, t', h, ?_⟩
  refine ⟨by rw [requested,(liveTx_some hl).2], ?_⟩
  rw [hl] at hp; dsimp only at hp
  unfold ZeroCopy.record
  simp only [Option.getD_some, hw, hc, List.isEmpty_nil, Bool.not_true, Bool.false_eq_true, ↓reduceIte]
  split_ifs at hp with h1 h2
  · obtain ⟨rfl, -⟩ := hp
    simp [h1]
  · obtain ⟨rfl, -⟩ := hp
    simp [show ¬ len.val > c.capacity.val by omega, codeOf, notExposed, refusalStatus]
  · obtain ⟨rfl, -⟩ := hp
    simp [show ¬ len.val > c.capacity.val by omega]

/-- **`release` is `reclaim`.** Returning the only loan of a slot frees it, as the specification frees
a shared slot that no ticket names. -/
theorem release_refines_reclaim {N : Usize} {t : lease.LeaseTable N} {p : ZeroCopy.Pool}
    (hr : PoolRel t p) (loan : lease.RxLease) {c : lease.Cell}
    (hl : liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (port : Port)
    (hnt : port.tickets.any (·.key.index == loan.slot.val) = false) :
    ∃ t' z, lease.LeaseTable.impl.release t loan = ok (.Ok (), t') ∧ p.cells[loan.slot.val]? = some z ∧
      PoolRel t' { p with cells := p.cells.set loan.slot.val (ZeroCopy.reclaim port (z, loan.slot.val)) } := by
  obtain ⟨r, t', h, hp⟩ := release_spec t loan
  rw [hl] at hp; obtain ⟨rfl, c', hrc, hcells, -⟩ := hp
  obtain ⟨-, hc, hs, hgen⟩ := liveCell_some hl
  obtain ⟨z, hz, hrel⟩ := forall2_get hr hc
  refine ⟨t', z, h, hz, ?_⟩
  unfold CellRel at hrel; rw [hs] at hrel
  obtain ⟨hzg, m, hm⟩ := hrel
  unfold PoolRel
  rw [hcells]
  refine forall2_set hr _ ?_
  obtain ⟨-, -, -, -, hs', hg'⟩ := hrc
  unfold CellRel; rw [hs']
  simp only [ZeroCopy.reclaim, hm, hnt, Bool.false_eq_true, ↓reduceIte, and_true]
  rw [hg', ← hzg.2, Nat.mod_add_mod, Nat.sub_add_cancel hzg.1]

/-! ## Receiving -/

/-- The specification's queue of a receiver, next to the table: its tickets name exactly the slots
that are ready on the route below the mark, oldest commit first. -/
structure QueueRel {N : Usize} (h : Transport.Handle) (t : lease.LeaseTable N) (route : frame.RouteHandle)
    (mark : U64) (q : List Ticket) (high : Nat → Nat := fun _ => 0) : Prop where
  /-- Every ticket names an eligible slot at its current tenure. -/
  sound : ∀ k ∈ q, ∃ (slot : U32) (c : lease.Cell), k.key = keyOf h slot c.generation (high slot.val) ∧
    t.cells.val[slot.val]? = some c ∧ Eligible c route mark
  /-- Every eligible slot has a ticket. -/
  complete : ∀ (i : Nat) (c : lease.Cell), t.cells.val[i]? = some c → Eligible c route mark →
    ∃ k ∈ q, k.key.index = i
  /-- Tickets are in commit order. -/
  ordered : q.Pairwise fun a b => ∀ c d, t.cells.val[a.key.index]? = some c →
    t.cells.val[b.key.index]? = some d → c.sequence.val < d.sequence.val

/-- **`take_ready` is `takeNext`.** Both deliver the least recent frame of the route, or both report
an empty queue. -/
theorem take_ready_refines_takeNext {N : Usize} (t : lease.LeaseTable N) (route : frame.RouteHandle)
    (mark : U64) (hN : N.val ≤ 4294967295) (h : Transport.Handle) (s : Port) (receiver : Nat)
    (hopen : s.closed = false) (hrec : h.route.receivers.contains receiver = true)
    (hpull : h.capability.methods.contains .pull = true) (hdel : h.route.delivery = .pull)
    {high : Nat → Nat} (hq : QueueRel h t route mark (s.queue receiver) high) :
    ∃ o t', lease.LeaseTable.impl.take_ready t route mark = ok (o, t') ∧
      ∃ k s', takeNext h s receiver false = .ok (k, s') ∧
        o.map (fun l => keyOf h l.slot l.generation (high l.slot.val)) = k.map Ticket.key := by
  obtain ⟨o, t', ht, -, -, hp⟩ := take_ready_spec t route mark
  refine ⟨o, t', ht, ?_⟩
  have hbase : takeNext h s receiver false = (match (s.queue receiver).head? with
      | none => .ok (none, s)
      | some k => .ok (some k, { s with queued := s.queued.erase k, held := k :: s.held, running := none })) := by
    simp only [takeNext, hopen, hrec, hpull, hdel]
    cases (s.queue receiver).head? <;> rfl
  rw [hbase]
  cases hqq : s.queue receiver with
  | nil =>
    rw [hqq] at hq
    refine ⟨none, s, rfl, ?_⟩
    cases o with
    | none => rfl
    | some l =>
      obtain ⟨c, hc, he, -⟩ := hp
      obtain ⟨k, hk, -⟩ := hq.complete _ c hc he; cases hk
  | cons k ks =>
    rw [hqq] at hq
    refine ⟨some k, _, rfl, ?_⟩
    obtain ⟨slot, c, hkey, hc, he⟩ := hq.sound k List.mem_cons_self
    cases o with
    | none =>
      obtain ⟨-, hnone | hbig⟩ := hp
      · exact absurd he (hnone _ c hc)
      · omega
    | some l =>
      obtain ⟨d, hd, hed, -, hg, -, hmin, -⟩ := hp
      have hle := hmin _ c hc he
      obtain ⟨k2, hk2, hki⟩ := hq.complete _ d hd hed
      have hkidx : k.key.index = slot.val := by rw [hkey]; rfl
      rcases List.mem_cons.mp hk2 with rfl | hk2
      · rw [hkidx] at hki
        have hs : slot = l.slot := UScalar.eq_of_val_eq hki
        subst hs
        rw [hc] at hd; cases hd
        simp only [Option.map_some, hkey, hg]
      · have := List.rel_of_pairwise_cons hq.ordered hk2 c d (by rw [hkidx]; exact hc) (by rw [hki]; exact hd)
        omega

/-! ## The zero-copy core -/

variable {S B N M : Usize}

open loopback.Loopback.Insts

open UpCoreAttributes

def transportId (i : UPProtocol.Basics.UUID) : Transport.Id :=
  ⟨UInt64.ofNat i.msb.val, UInt64.ofNat i.lsb.val⟩

def transportUri (u : UPProtocol.Basics.UUri) : Transport.Uri :=
  ⟨u.authorityName,u.typeId.val,u.instanceId.val,u.major.val,u.resourceId.val⟩

/-- The transport's numeric fields and optional body must describe this very
header. An omitted TTL has the data-model value zero. The binding supplies the
format separately. Reservation checks payload length without inspecting its contents. -/
def MessageAgrees (m : frame.FrameMeta N M) (x : Transport.Message) : Prop :=
  let a := absView (ownedView m.attributes)
  a.id.map transportId = some x.id ∧ a.kind = x.kind ∧
  a.source.map transportUri = some x.source ∧ a.sink.map transportUri = x.sink ∧
  a.priority = Int32.ofNat x.priority.rank ∧ a.ttl.val = x.ttl.getD 0 ∧
  a.permissionLevel.map (·.val) = x.permission ∧ a.commstatus = x.status ∧
  a.requestId.map transportId = x.requestId ∧ a.token = x.token ∧
  a.traceparent = x.trace ∧ a.encoding.map (·.val) = x.encoding ∧
  m.payload_len.map (·.val) = x.payload.map List.length

open UpCoreUri (absUUri AuthorityWf)

def EndpointsWf (src dst : Option uri.UUri) : Prop :=
  (∀ u ∈ src, AuthorityWf u.authority_field) ∧ (∀ u ∈ dst, AuthorityWf u.authority_field)

/-- The endpoints of the prepared route project to the pinned transport route.
The binding also identifies the serialized, bounded, zero-length-capable profile. -/
structure Prepared (e : loopback.RouteEntry) (r : Transport.Route) : Prop where
  wf : EndpointsWf e.source e.sink
  source : (e.source.map absUUri).map transportUri = some r.source
  sink : (e.sink.map absUUri).map transportUri = r.sink
  wire : r.wire = .serialized
  extents : r.effectiveExtents = .bounded
  empty : r.zeroLength = true

theorem transportUri_injective : Function.Injective transportUri := by
  rintro ⟨a,b,c,d,e⟩ ⟨f,g,i,j,k⟩ h
  simp only [transportUri, Transport.Uri.mk.injEq] at h
  obtain ⟨rfl,hb,hc,hd,he⟩ := h
  rw [Fin.ext hb, Fin.ext hc, Fin.ext hd, Fin.ext he]

theorem matches_endpoints {e : loopback.RouteEntry} {r : Transport.Route}
    {m : frame.FrameMeta N M} {x : Transport.Message}
    (prepared : Prepared e r) (wf : EndpointsWf m.attributes.source m.attributes.sink)
    (agrees : MessageAgrees m x) :
    Matches e m ↔ e.format = m.format ∧ r.source = x.source ∧ r.sink = x.sink := by
  have hs : (m.attributes.source.map absUUri).map transportUri = some x.source := agrees.2.2.1
  have hd : (m.attributes.sink.map absUUri).map transportUri = x.sink := agrees.2.2.2.1
  rw [Matches, optRel_uuri_abs _ _ prepared.wf.1 wf.1, optRel_uuri_abs _ _ prepared.wf.2 wf.2,
    ← map_inj_iff transportUri_injective, ← map_inj_iff transportUri_injective
      (e.sink.map absUUri) (m.attributes.sink.map absUUri), hs, hd, prepared.source, prepared.sink,
    Option.some.injEq]

/-- For a valid serialized message, the prepared endpoints and length imply acceptance. -/
theorem prepared_accepts {e : loopback.RouteEntry} {r : Transport.Route}
    {m : frame.FrameMeta N M} {x : Transport.Message}
    (prepared : Prepared e r) (wf : EndpointsWf m.attributes.source m.attributes.sink)
    (agrees : MessageAgrees m x) (same : Matches e m)
    (valid : x.valid = true) (fits : x.bytes.length ≤ r.maxBytes) : r.accepts x = true := by
  obtain ⟨-,hs,hd⟩ := (matches_endpoints prepared wf agrees).mp same
  simp [Transport.Route.accepts, valid, hs, hd, prepared.extents, Extents.admits, fits,
    prepared.empty, prepared.wire]

theorem endpoint_rejection {lb : LB S B N M} {route : frame.RouteHandle} {e : loopback.RouteEntry}
    (m : frame.FrameMeta N M) (payload : Option (Slice U8))
    (sending : sendRoute lb route = .Ok e) (bad : ¬ Matches e m) :
    Up_coreTransportUZeroCopyTransportCore.reserve_loan lb route m =
      ok (.Err (codeOf .InvalidArgument),lb) ∧
    Up_coreTransportUTransportCore.send lb route m payload =
      ok (.Err (settledNotExposed (codeOf .InvalidArgument)),lb) := by
  obtain ⟨r,h,hp⟩ := reserve_frame_spec lb route m
  rw [sending] at hp
  simp only [bad, not_false_eq_true, true_or, ↓reduceIte] at hp
  subst r
  refine ⟨h, ?_⟩
  obtain ⟨v,hv,b,g⟩ := publish_copy_spec _ (loopback_zc_total S B N M) lb route m payload
  rw [classic_send_eq,hv]
  by_cases okm : Describes m payload ∧ SendOK m
  · obtain ⟨rr,bus,hres,p⟩ := g okm
    change loopback.Loopback.impl.reserve_frame lb route m = _ at hres
    rw [h] at hres; simp only [ok.injEq, Prod.mk.injEq] at hres
    obtain ⟨rfl,rfl⟩ := hres
    rw [p]
    simp [notExposed, settledNotExposed, refusalNonZero, refusalStatus, codeOf]
  · rw [b okm]
    simp [notExposed, settledNotExposed, refusalNonZero, refusalStatus, codeOf]

theorem owned_endpoint_rejection (lb : LB S B N M) (res : lease.TxReservation)
    (m : frame.FrameMeta N M) (p : Option (Slice U8)) (c : lease.Cell) (e : loopback.RouteEntry)
    (hl : liveTx lb.lanes res = some c)
    (own : ownedCheck lb res.slot.val p.isSome = .Ok ())
    (ho : openRoute lb c.route = some e) (bad : ¬ Matches e m) :
    Up_coreTransportUOwnedTransportCore.handoff lb res m p =
      ok (.Err ⟨codeOf .InvalidArgument,.NotExposed,some res⟩,lb) := by
  obtain ⟨a,ha,hp⟩ := accepts_spec lb c.route c.capacity m p
  rw [ho] at hp
  rw [hp.2 (fun h => bad h.2.1)] at ha
  simp only [owned_handoff_eq,loopback.Loopback.impl.hand_off,reserved_spec,hl,bind_ok,uncurry_apply_pair,
    tx_slot_spec,lift,is_some_eq,check_owned_spec,cast_u32_usize,own,ha,kept_spec]
  rfl

/-- A wrong port cannot consume either kind of live local grant. -/
theorem foreign_writer_recovery (lb : LB S B N M) (res : lease.TxReservation) (len : Option U32)
    (wrong : res.origin ≠ lb.lanes.origin) :
    let refusal : transport.CommitRefused := ⟨codeOf .FailedPrecondition,.NotExposed,some res⟩
    Up_coreTransportUZeroCopyTransportCore.abort_loan lb res = ok (.Err refusal,lb) ∧
    Up_coreTransportUOwnedTransportCore.abort_owned lb res = ok (.Err refusal,lb) ∧
    Up_coreTransportUZeroCopyTransportCore.commit_loan lb res len = ok (.Err refusal,lb) := by
  obtain ⟨rr,t,h,hg⟩ := give_up_spec lb res
  rw [(foreign_reservation_refused lb.lanes res 0#u32 wrong).2.2] at h
  simp only [ok.injEq, Prod.mk.injEq] at h
  obtain ⟨rfl,rfl⟩ := h
  obtain ⟨r,hp,post⟩ := publish_spec lb res len
  have no : liveTx lb.lanes res = none := by simp [liveTx, liveCell, wrong]
  rw [no] at post
  simp only [post, rejectTx, wrong, ↓reduceIte] at hg hp
  exact ⟨hg,hg,hp⟩

theorem foreign_reader_recovery (lb : LB S B N M) (loan : lease.RxLease)
    (wrong : loan.origin ≠ lb.lanes.origin) :
    Up_coreTransportUZeroCopyTransportCore.return_loan lb loan =
      ok (.Err ⟨codeOf .FailedPrecondition,some loan⟩,lb) := by
  obtain ⟨rr,t,h,hg⟩ := give_back_spec lb loan
  rw [(foreign_loan_refused lb.lanes loan wrong).2.2] at h
  simp only [ok.injEq, Prod.mk.injEq] at h
  obtain ⟨rfl,rfl⟩ := h
  simp only [rejectRx, wrong, ↓reduceIte] at hg
  exact hg

/-- Even an exact reconstruction of the public fields is not a local grant. -/
theorem issued_names_inert (t : lease.LeaseTable N) (o : frame.TransportOrigin)
    (slot : U32) (g : U64) (cap : U32) :
    liveTx t ⟨false,o,slot,g,cap⟩ = none ∧ liveCell t false o slot.val g .Loaned = none := by
  simp [liveTx, liveCell]

/-- No precondition on the route or frame shape is needed to rule out a
successful grant for a bad header. Lookup errors retain their precedence. -/
theorem zc_reserve_rejects_invalid (lb : LB S B N M) (route : frame.RouteHandle)
    (m : frame.FrameMeta N M) (bad : ¬ SendOK m) :
    ∃ e, Up_coreTransportUZeroCopyTransportCore.reserve_loan lb route m = ok (.Err e,lb) :=
  ⟨_,reserve_rejected lb route m bad⟩

/-- On admitted, corresponding headers, allocation agrees with the pinned
grant operation, including capacity and route errors. Rejection of raw headers
is independent of this correspondence, as shown above. -/
theorem zc_reserve_refines_grant {lb : LB S B N M} {p : ZeroCopy.Pool} {h : Transport.Handle}
    (hr : PoolRel lb.lanes p) (hb : Bound h p) (hS : S.val ≤ 4294967295) (route : frame.RouteHandle)
    (m : frame.FrameMeta N M) (attrs : Transport.Message)
    (admitted : SendOK m) (agrees : MessageAgrees m attrs)
    (hclosed : openRoute lb route = none ↔ p.port.closed = true)
    (he : ∀ e, openRoute lb route = some e → (directionAllows e.direction).1 = true ∧
      Matches e m ∧ e.max_payload_len.val = h.route.maxBytes) :
    ∃ r lb', Up_coreTransportUZeroCopyTransportCore.reserve_loan lb route m = ok (r, lb') ∧
      MessageAgrees m attrs ∧
      match r with
      | .Ok res => ∃ p', ZeroCopy.grant h p (metaLen m) attrs =
          .ok (poolKey h p' res.slot res.generation, p') ∧ PoolRel lb'.lanes p'
      | .Err e => lb'.lanes = lb.lanes ∧ lb'.slots = lb.slots ∧ lb'.metas = lb.metas ∧
          lb'.meta_present = lb.meta_present ∧ lb'.owned_present = lb.owned_present ∧
          lb'.routes = lb.routes ∧ ∃ code, e = codeOf code ∧
          ZeroCopy.grant h p (metaLen m) attrs = .error (absUCode code) := by
  obtain ⟨⟨r, lb'⟩, hf, hp⟩ := reserve_frame_spec lb route m
  refine ⟨r, lb', hf, agrees, ?_⟩
  cases ho : openRoute lb route with
  | none =>
    have hc := hclosed.mp ho
    simp only [sendRoute, ho, Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, .NotFound, rfl, by simp [ZeroCopy.grant, hc]; rfl⟩
  | some e =>
    have hc : p.port.closed = false := by
      cases h2 : p.port.closed
      · rfl
      · rw [hclosed.mpr h2] at ho; cases ho
    obtain ⟨h1, h2, h3⟩ := he e ho
    have hh : ¬ (¬ Matches e m ∨ ¬ SendOK m) := fun h => h.elim (· h2) (· admitted)
    simp only [sendRoute, ho, h1, ↓reduceIte, hh] at hp
    obtain ⟨snap, rr, lb1, _, _, hcl, hp⟩ := hp
    obtain ⟨⟨r2, lb2⟩, hcl2, hcp⟩ := claim_spec lb route e.max_payload_len (frameLen m)
    rw [hcl] at hcl2; simp only [ok.injEq, Prod.mk.injEq] at hcl2; obtain ⟨rfl, rfl⟩ := hcl2
    have hfl : (frameLen m).val = metaLen m := frameLen_val m
    rw [hfl, h3] at hcp
    split_ifs at hcp with hlt
    · simp only [Prod.mk.injEq] at hcp; obtain ⟨rfl, rfl⟩ := hcp
      simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
      exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, .InvalidArgument, rfl, by simp [ZeroCopy.grant, hc, hb.1, hb.2, hlt]; rfl⟩
    · obtain ⟨cap, hcap, r3, lt, hres, hcp⟩ := hcp
      obtain ⟨r4, t4, hres2, hg⟩ := reserve_refines_grant hr hb hc hS route cap (by omega) attrs
      rw [hres] at hres2; simp only [ok.injEq, Prod.mk.injEq] at hres2; obtain ⟨rfl, rfl⟩ := hres2
      rw [hcap] at hg
      cases r3 with
      | Err x =>
        obtain ⟨re, hpe⟩ := hcp
        simp only [Prod.mk.injEq] at hpe; obtain ⟨rfl, rfl⟩ := hpe
        simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
        exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, .ResourceExhausted, hg.2.1, hg.2.2⟩
      | Ok res =>
        obtain ⟨pi, hpe⟩ := hcp
        simp only [Prod.mk.injEq] at hpe; obtain ⟨rfl, rfl⟩ := hpe
        simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
        obtain ⟨p', hgr, hrel, -⟩ := hg
        exact ⟨p', hgr, hrel⟩

/-- **A commit on a closed route is `submit` on a closed pool**: `NotFound`, never exposed, and the
slot is given back. -/
theorem zc_commit_closed_refines_submit {lb : LB S B N M} {p : ZeroCopy.Pool} {h : Transport.Handle}
    (hr : PoolRel lb.lanes p) (hb : Bound h p) (hc : p.port.closed = true) (res : lease.TxReservation)
    (w : Option U32) {c : lease.Cell}
    (hl : liveTx lb.lanes res = some c)
    (ho : openRoute lb c.route = none) (route : Nat) (ev : Signal) :
    ∃ lb', Up_coreTransportUZeroCopyTransportCore.commit_loan lb res w = ok (.Err (notExposed (codeOf .NotFound)), lb') ∧
      (ZeroCopy.submit h p (poolKey h p res.slot res.generation) route ev).1 = absUCode .NotFound ∧
      PoolRel lb'.lanes (ZeroCopy.submit h p (poolKey h p res.slot res.generation) route ev).2 := by
  obtain ⟨⟨r, lb'⟩, hpub, hp⟩ := publish_spec lb res w
  rw [hl] at hp; dsimp only at hp; rw [ho] at hp
  obtain ⟨rfl, hgu⟩ := hp
  obtain ⟨rr, lt, hab, hgu2⟩ := give_up_spec lb res
  rw [hgu] at hgu2; simp only [ok.injEq, Prod.mk.injEq] at hgu2; obtain ⟨rfl, hlb⟩ := hgu2
  obtain ⟨r2, t2, hab2, hrf⟩ := abort_refines_giveBack hr hb res (liveCell_some (liveTx_some hl).1).1
  rw [hab] at hab2; simp only [ok.injEq, Prod.mk.injEq] at hab2; obtain ⟨rfl, rfl⟩ := hab2
  obtain ⟨p', hgb, -, -, hrel⟩ := hrf
  refine ⟨lb', ?_, ?_, ?_⟩
  · exact hpub
  · simp [ZeroCopy.submit, hc]; rfl
  · simp only [ZeroCopy.submit, hc, ↓reduceIte, hgb, Option.getD_some]
    rw [hlb]; exact hrel

/-- For an open writer, either endpoint mismatch refuses before exposure on both sides.
The rejected commit gives the slot back and leaves the two pools related. -/
theorem zc_open_endpoint_rejection {lb : LB S B N M} {p : ZeroCopy.Pool} {h : Transport.Handle}
    (hr : PoolRel lb.lanes p) (hb : Bound h p) (hc : p.port.closed = false)
    (res : lease.TxReservation) (len : Option U32) (ev : Signal)
    (c : lease.Cell) (e : loopback.RouteEntry) (m : frame.FrameMeta N M) (slot : ZeroCopy.Slot)
    (live : liveTx lb.lanes res = some c) (opened : openRoute lb c.route = some e)
    (stored : slotMeta lb res.slot.val = some m)
    (writer : CheckedWriter h p res slot)
    (agrees : MessageAgrees { m with payload_len := len } (ZeroCopy.materialize slot))
    (prepared : Prepared e h.route) (wf : EndpointsWf m.attributes.source m.attributes.sink)
    (bad : h.route.source ≠ (ZeroCopy.materialize slot).source ∨
      h.route.sink ≠ (ZeroCopy.materialize slot).sink) :
    let k := poolKey h p res.slot res.generation
    ∃ lb', Up_coreTransportUZeroCopyTransportCore.commit_loan lb res len =
        ok (.Err (notExposed (codeOf .InvalidArgument)), lb') ∧
      ZeroCopy.submit h p k k.route ev = (.invalidArgument, (ZeroCopy.giveBack h p k).getD p) ∧
      PoolRel lb'.lanes (ZeroCopy.submit h p k k.route ev).2 := by
  dsimp only
  have mismatch : ¬ Matches e m := by
    intro same
    obtain ⟨-,hs,hd⟩ := (matches_endpoints (m := { m with payload_len := len }) prepared wf agrees).mp same
    exact bad.elim (· hs) (· hd)
  have reject : h.route.accepts (ZeroCopy.materialize slot) = false := by
    rcases bad with b | b <;> simp [Transport.Route.accepts, b]
  obtain ⟨⟨r,lb'⟩,hpub,hp⟩ := publish_spec lb res len
  rw [live] at hp; dsimp only at hp; rw [opened] at hp
  obtain ⟨rfl,hgu⟩ := hp.1 (by
    intro x hx possible
    rw [stored] at hx; cases hx
    exact mismatch possible.1)
  obtain ⟨rr,lt,hab,hgu2⟩ := give_up_spec lb res
  rw [hgu] at hgu2; simp only [ok.injEq, Prod.mk.injEq] at hgu2; obtain ⟨rfl,hlb⟩ := hgu2
  obtain ⟨r2,t2,hab2,hrf⟩ := abort_refines_giveBack hr hb res (liveCell_some (liveTx_some live).1).1
  rw [hab] at hab2; simp only [ok.injEq, Prod.mk.injEq] at hab2; obtain ⟨rfl,rfl⟩ := hab2
  obtain ⟨p',hgb,-,-,hrel⟩ := hrf
  refine ⟨lb',hpub,?_,?_⟩
  · simp [ZeroCopy.submit, hc, hb.2, writer.1, reject]
  · simp [ZeroCopy.submit, hc, hb.2, writer.1, reject, hgb, hlb]
    exact hrel

/-- A successful local commit and a successful publication in the pinned pool.
The caller supplies the corresponding open route and live writer, evidence of
the initialized sample and its exact extent, and a signal that publishes to at
least one receiver. No queue, signal or sample assumption follows from grant.
The two post-states are specified separately, without assuming a global
simulation of external delivery. -/
theorem zc_commit_and_submit {lb : LB S B N M} {p : ZeroCopy.Pool} {h : Transport.Handle}
    (res : lease.TxReservation) (len : Option U32) (ev : Signal)
    (c : lease.Cell) (e : loopback.RouteEntry) (m : frame.FrameMeta N M)
    (slot : ZeroCopy.Slot)
    (live : liveTx lb.lanes res = some c)
    (opened : openRoute lb c.route = some e)
    (hrecv : (directionAllows e.direction).2 = true)
    (stored : slotMeta lb res.slot.val = some m)
    (hsend : SendOK m)
    (hseal : CanPublish e m len)
    (fits : (writtenLen len).val ≤ c.capacity.val)
    (seq : lb.lanes.next_sequence.val ≠ U64.max)
    (bound : Bound h p) (openPort : p.port.closed = false)
    (writer : CheckedWriter h p res slot)
    (agrees : MessageAgrees { m with payload_len := len } (ZeroCopy.materialize slot))
    (size : ZeroCopy.exactSize h.route slot = true)
    (prepared : Prepared e h.route) (wf : EndpointsWf m.attributes.source m.attributes.sink)
    (valid : (ZeroCopy.materialize slot).valid = true)
    (ready : (consume h (ZeroCopy.physical slot) .send).isNone = false)
    (signal : (Transport.publish h.route p.port (poolKey h p res.slot res.generation) ev).code = .ok)
    (exposed : (Transport.publish h.route p.port (poolKey h p res.slot res.generation) ev).exposed.isEmpty = false) :
    let k := poolKey h p res.slot res.generation
    let result := Transport.publish h.route p.port k ev
    let msg := ZeroCopy.materialize slot
    ∃ lb', Up_coreTransportUZeroCopyTransportCore.commit_loan lb res len = ok (.Ok (),lb') ∧
      slotMeta lb' res.slot.val = some { m with payload_len := len } ∧
      SendOK { m with payload_len := len } ∧ MessageAgrees { m with payload_len := len } msg ∧
      msg.valid = true ∧
      ZeroCopy.submit h p k k.route ev =
        (.ok,ZeroCopy.reconcile { p with cells := p.cells.set k.index ⟨k.generation,.shared msg⟩ } result.port) := by
  dsimp only
  have bytes : (ZeroCopy.materialize slot).bytes.length ≤ h.route.maxBytes := by
    unfold ZeroCopy.exactSize at size
    simp only [Bool.and_eq_true_iff, decide_eq_true_eq, beq_iff_eq] at size
    have total := size.1.1.1.1.2
    have within := size.1.1.2
    cases he : slot.length <;> simp [ZeroCopy.materialize, Message.bytes, he] at within ⊢
    omega
  have accept := prepared_accepts (m := { m with payload_len := len }) prepared wf agrees hseal.1 valid bytes
  obtain ⟨r,lb',hp,hcommit⟩ := zc_commit_spec lb res len
  obtain ⟨r',hp',post⟩ := publish_spec lb res len
  rw [hp] at hp'; simp only [ok.injEq] at hp'; subst hp'
  rw [live] at post
  dsimp only at post
  rw [opened] at post
  obtain ⟨rr,lt,hc,hresult⟩ := post.2 m stored hseal
  obtain ⟨rr',lt',hc',hcpost⟩ := commit_spec lb.lanes res (writtenLen len)
  rw [hc] at hc'; simp only [ok.injEq, Prod.mk.injEq] at hc'; obtain ⟨rfl,rfl⟩ := hc'
  rw [live] at hcpost
  simp only [Nat.not_lt.mpr fits, seq, ↓reduceIte] at hcpost
  rw [hcpost.1, hrecv] at hresult
  simp only [Bool.true_eq_false, and_false, ↓reduceIte] at hresult
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj hresult
  have hpres : lb.meta_present.val[res.slot.val]? = some true := by
    unfold slotMeta at stored
    cases hp0 : lb.meta_present.val[res.slot.val]? with
    | none => rw [hp0] at stored; cases stored
    | some b => cases b with | false => rw [hp0] at stored; cases stored | true => rfl
  have hml : res.slot.val < lb.metas.val.length := by
    have := getElem?_lt hpres; rw [array_len] at this ⊢; exact this
  refine ⟨_, hcommit, ?_, admits_preserves_sendOK hsend hseal.2, agrees, ?_, ?_⟩
  · simp only [slotMeta, afterCommit, Array.set_val_eq, cast_u32_usize, hpres, List.getElem?_set_self hml]
  · exact valid
  · simp [ZeroCopy.submit, openPort, bound.2, writer.1, size, accept, ready, exposed, signal]

/-- **A `SendOnly` commit refines an unexposed `submit`**: when the route has no local
receiver (`(directionAllows e.direction).2 = false`) and `Transport.publish` exposes
no recipients, `commit_loan` succeeds, reclaims the slot to `.Free`, wipes its payload and
metadata, and refines `ZeroCopy.submit` giving the slot back with `.ok`. -/
theorem zc_send_only_commit_refines_submit {lb : LB S B N M} {p : ZeroCopy.Pool}
    {h : Transport.Handle}
    (hr : PoolRel lb.lanes p)
    (res : lease.TxReservation) (len : Option U32) (ev : Signal)
    (c : lease.Cell) (e : loopback.RouteEntry) (m : frame.FrameMeta N M)
    (slot : ZeroCopy.Slot)
    (live : liveTx lb.lanes res = some c)
    (opened : openRoute lb c.route = some e)
    (hrecv : (directionAllows e.direction).2 = false)
    (stored : slotMeta lb res.slot.val = some m)
    (hseal : CanPublish e m len)
    (fits : (writtenLen len).val ≤ c.capacity.val)
    (seq : lb.lanes.next_sequence.val ≠ U64.max)
    (bound : Bound h p) (openPort : p.port.closed = false)
    (writer : CheckedWriter h p res slot)
    (agrees : MessageAgrees { m with payload_len := len } (ZeroCopy.materialize slot))
    (size : ZeroCopy.exactSize h.route slot = true)
    (prepared : Prepared e h.route) (wf : EndpointsWf m.attributes.source m.attributes.sink)
    (valid : (ZeroCopy.materialize slot).valid = true)
    (ready : (consume h (ZeroCopy.physical slot) .send).isNone = false)
    (signal : (Transport.publish h.route p.port (poolKey h p res.slot res.generation) ev).code = .ok)
    (unexposed : (Transport.publish h.route p.port (poolKey h p res.slot res.generation) ev).exposed.isEmpty = true) :
    let k := poolKey h p res.slot res.generation
    ∃ lb', Up_coreTransportUZeroCopyTransportCore.commit_loan lb res len = ok (.Ok (), lb') ∧
      ZeroCopy.submit h p k k.route ev = (.ok, (ZeroCopy.giveBack h p k).getD p) ∧
      PoolRel lb'.lanes (ZeroCopy.submit h p k k.route ev).2 ∧
      lb'.slots.val = lb.slots.val.set res.slot.val (zeroSlot B) ∧
      slotMeta lb' res.slot.val = none := by
  dsimp only
  have bytes : (ZeroCopy.materialize slot).bytes.length ≤ h.route.maxBytes := by
    unfold ZeroCopy.exactSize at size
    simp only [Bool.and_eq_true_iff, decide_eq_true_eq, beq_iff_eq] at size
    have total := size.1.1.1.1.2
    have within := size.1.1.2
    cases he : slot.length <;> simp [ZeroCopy.materialize, Message.bytes, he] at within ⊢
    omega
  have accept := prepared_accepts (m := { m with payload_len := len }) prepared wf agrees hseal.1 valid bytes
  have hsub : ZeroCopy.submit h p (poolKey h p res.slot res.generation)
      (poolKey h p res.slot res.generation).route ev =
      (.ok, (ZeroCopy.giveBack h p (poolKey h p res.slot res.generation)).getD p) := by
    simp [ZeroCopy.submit, openPort, bound.2, writer.1, size, accept, ready, unexposed, signal]
  obtain ⟨r, lb', hp, hcommit⟩ := zc_commit_spec lb res len
  obtain ⟨r', hp', post⟩ := publish_spec lb res len
  rw [hp] at hp'; simp only [ok.injEq] at hp'; subst hp'
  rw [live] at post; dsimp only at post; rw [opened] at post
  obtain ⟨rr, lt, hc, hresult⟩ := post.2 m stored hseal
  obtain ⟨rr', lt', hc', hcpost⟩ := commit_spec lb.lanes res (writtenLen len)
  rw [hc] at hc'; simp only [ok.injEq, Prod.mk.injEq] at hc'; obtain ⟨rfl, rfl⟩ := hc'
  rw [live] at hcpost
  simp only [Nat.not_lt.mpr fits, seq, ↓reduceIte] at hcpost
  obtain ⟨rfl, hcells, -⟩ := hcpost
  simp only [hrecv, and_self, ↓reduceIte] at hresult
  obtain ⟨d, lt2, hd, hresult⟩ := hresult
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj hresult
  obtain ⟨d2, lt3, hd2, -, -, hdp⟩ := discard_spec lt res.slot c.route
  rw [hd] at hd2; simp only [ok.injEq, Prod.mk.injEq] at hd2; obtain ⟨rfl, rfl⟩ := hd2
  obtain ⟨-, hcell, hst, hgen⟩ := liveCell_some (liveTx_some live).1
  have hcl := getElem?_lt hcell
  have hltcell : lt.cells.val[res.slot.val]? =
      some { c with state := .Ready, len := writtenLen len, sequence := lb.lanes.next_sequence } := by
    rw [hcells]; exact List.getElem?_set_self hcl
  rw [hltcell] at hdp
  simp only [and_self, ↓reduceIte] at hdp
  obtain ⟨rfl, c', hrc, hcells'⟩ := hdp
  have hcells2 : lt2.cells.val = lb.lanes.cells.val.set res.slot.val c' := by
    rw [hcells', hcells, List.set_set]
  have hgb : ZeroCopy.giveBack h p (poolKey h p res.slot res.generation) =
      some { p with
        cells := p.cells.set res.slot.val ⟨(poolKey h p res.slot res.generation).generation, .free⟩,
        returns := p.returns + 1 } := by
    unfold ZeroCopy.giveBack
    rw [writer.1]
    rfl
  obtain ⟨z, hz, hrel⟩ := forall2_get hr hcell
  unfold CellRel at hrel; rw [hst] at hrel
  refine ⟨_, hcommit, hsub, ?_, ?_, ?_⟩
  · rw [hsub, hgb, Option.getD_some]
    unfold PoolRel
    simp only [wiped, hcells2]
    refine forall2_set hr _ ?_
    obtain ⟨-, -, -, -, hs', hg2⟩ := hrc
    unfold CellRel; rw [hs']
    refine ⟨?_, rfl⟩
    have ht := (tenure_eq z.generation res.generation).mpr ⟨hrel.1.1, hrel.1.2.trans (congrArg _ hgen)⟩
    simp only [poolKey, keyOf, epoch, hz, Option.map_some, Option.getD_some, ← ht, hg2]
    rw [← hrel.1.2, Nat.mod_add_mod, Nat.sub_add_cancel hrel.1.1]
  · simp only [wiped, Array.set_val_eq, cast_u32_usize]
  · simpa [cast_u32_usize] using slotMeta_wiped_self { lb with lanes := lt2 } (UScalar.cast .Usize res.slot)

/-- **Closing twice succeeds**, as the specification's `close` of an unknown route does. -/
theorem zc_close_again_refines {lb : LB S B N M} {h : frame.RouteHandle} (hc : ClosedBefore lb h)
    (b : Boundary) (push : Bool) :
    ∃ r lb', Up_coreTransportUZeroCopyTransportCore.close_route lb h = ok (r, lb') ∧ lb' = lb ∧ r = .Ok () ∧
      Transport.unknown b push .close = absUCode .Ok := by
  obtain ⟨r, lb', hr, h1, -, -⟩ := retire_route_spec lb h
  exact ⟨r, lb', hr, (h1 hc).2, (h1 hc).1, rfl⟩

/-- **`abort` of the zero-copy core is `giveBack`**, and the slot is wiped before it can be granted
again. -/
theorem zc_abort_refines_giveBack {lb : LB S B N M} {p : ZeroCopy.Pool} {h : Transport.Handle}
    (hr : PoolRel lb.lanes p) (hb : Bound h p) (res : lease.TxReservation)
    (ho : res.origin = lb.lanes.origin) :
    ∃ r lb', Up_coreTransportUZeroCopyTransportCore.abort_loan lb res = ok (r, lb') ∧
      match r with
      | .Ok _ => ∃ p', ZeroCopy.giveBack h p (poolKey h p res.slot res.generation) = some p' ∧
          PoolRel lb'.lanes p' ∧
          lb'.slots.val = lb.slots.val.set res.slot.val (zeroSlot B) ∧
          slotMeta lb' res.slot.val = none
      | .Err e => e = rejectTx lb.lanes.origin res ∧ lb' = lb ∧
          (∀ w, ¬ CheckedWriter h p res w) ∧ checkedGiveBack h p res = p := by
  obtain ⟨rr, lt, hab, hgu⟩ := give_up_spec lb res
  obtain ⟨r2, t2, hab2, hrf⟩ := abort_refines_giveBack hr hb res ho
  rw [hab] at hab2; simp only [ok.injEq, Prod.mk.injEq] at hab2; obtain ⟨rfl, rfl⟩ := hab2
  refine ⟨rr, _, hgu, ?_⟩
  cases rr with
  | Ok u =>
    obtain ⟨p', hg, -, -, hrel⟩ := hrf
    exact ⟨p', hg, hrel, by simp only [wiped, Array.set_val_eq, cast_u32_usize],
      by simpa [cast_u32_usize] using slotMeta_wiped_self { lb with lanes := lt } (UScalar.cast .Usize res.slot)⟩
  | Err e => exact ⟨hrf.1, rfl, hrf.2.2⟩

/-- **`try_receive` of the zero-copy core is `takeNext`** on an open route that receives. -/
theorem zc_try_receive_refines_takeNext {lb : LB S B N M} (route : frame.RouteHandle)
    (mark : frame.DrainMark) (hS : S.val ≤ 4294967295) (h : Transport.Handle) (s : Port) (receiver : Nat)
    {e : loopback.RouteEntry} (he : openRoute lb route = some e)
    (hdir : (directionAllows e.direction).2 = true) (hopen : s.closed = false)
    (hrec : h.route.receivers.contains receiver = true)
    (hpull : h.capability.methods.contains .pull = true) (hdel : h.route.delivery = .pull)
    {high : Nat → Nat} (hq : QueueRel h lb.lanes route mark (s.queue receiver) high) :
    ∃ r lb', Up_coreTransportUZeroCopyTransportCore.try_receive_loan lb route mark = ok (.Ok r, lb') ∧
      ∃ k s', takeNext h s receiver false = .ok (k, s') ∧
        (match r with
          | .Frame l => some (keyOf h l.slot l.generation (high l.slot.val))
          | _ => none) = k.map Ticket.key := by
  obtain ⟨r, lb', ht, htr⟩ := zc_try_receive_spec lb route mark
  obtain ⟨x, hx, hp⟩ := take_spec lb route mark
  rw [ht] at hx; simp only [ok.injEq] at hx; subst hx
  rw [he] at hp; dsimp only at hp; rw [hdir] at hp; simp only [↓reduceIte] at hp
  obtain ⟨o, lt, hto, hp⟩ := hp
  simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
  obtain ⟨o2, t2, hto2, k, s', hk, hkey⟩ :=
    take_ready_refines_takeNext lb.lanes route mark hS h s receiver hopen hrec hpull hdel hq
  rw [hto] at hto2; simp only [ok.injEq, Prod.mk.injEq] at hto2; obtain ⟨rfl, rfl⟩ := hto2
  cases o with
  | none => exact ⟨.Empty, _, htr, k, s', hk, hkey⟩
  | some l => exact ⟨.Frame l, _, htr, k, s', hk, hkey⟩

/-- **`return_loan` of the zero-copy core is `reclaim`** for the only loan of a slot, and the slot is
wiped. -/
theorem zc_return_loan_refines_reclaim {lb : LB S B N M} {p : ZeroCopy.Pool} (hr : PoolRel lb.lanes p)
    (loan : lease.RxLease) {c : lease.Cell}
    (hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (port : Port)
    (hnt : port.tickets.any (·.key.index == loan.slot.val) = false) :
    ∃ lb' z, Up_coreTransportUZeroCopyTransportCore.return_loan lb loan = ok (.Ok (), lb') ∧
      p.cells[loan.slot.val]? = some z ∧
      PoolRel lb'.lanes
        { p with cells := p.cells.set loan.slot.val (ZeroCopy.reclaim port (z, loan.slot.val)) } ∧
      lb'.slots.val = lb.slots.val.set loan.slot.val (zeroSlot B) := by
  obtain ⟨rr, lt, hrl, hgb⟩ := give_back_spec lb loan
  obtain ⟨t', z, hrl2, hz, hrel⟩ := release_refines_reclaim hr loan hl port hnt
  rw [hrl] at hrl2; simp only [ok.injEq, Prod.mk.injEq] at hrl2; obtain ⟨rfl, rfl⟩ := hrl2
  exact ⟨_, z, hgb, hz, hrel, by simp only [wiped, Array.set_val_eq, cast_u32_usize]⟩

end UpCoreTransport
