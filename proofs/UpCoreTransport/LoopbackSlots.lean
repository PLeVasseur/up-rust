-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Loopback

/-!
# `up_core::loopback`: slots, commits, loans and copies

Continues `UpCoreTransport.Loopback` with the steps that use slots.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport
open scoped Classical

variable {S B N M : Usize}

/-! ## Reserving -/

/-- The route a send may use: `NotFound` when it is not open, `FailedPrecondition` when it only
receives. -/
def sendRoute (lb : LB S B N M) (h : frame.RouteHandle) :
    core.result.Result loopback.RouteEntry status.UStatusCode :=
  match openRoute lb h with
  | none => .Err (codeOf .NotFound)
  | some e => if (directionAllows e.direction).1 then .Ok e
      else .Err (codeOf .FailedPrecondition)

theorem sending_spec (lb : LB S B N M) (h : frame.RouteHandle) :
    loopback.Loopback.impl.sending lb h = ok (sendRoute lb h) := by
  unfold loopback.Loopback.impl.sending sendRoute
  rw [route_spec, bind_ok]
  cases openRoute lb h with
  | none => rfl
  | some e =>
    simp only [allows_send_spec, bind_ok]
    cases (directionAllows e.direction).1 <;> simp [status_eq]

theorem clamp_u16_spec (n : Usize) :
    ∃ r, loopback.clamp_u16 n = ok r ∧ r.val = min n.val 65535 := by
  unfold loopback.clamp_u16
  by_cases h : n > 65535#usize
  · refine ⟨65535#u16, by simp only [h, ↓reduceIte], ?_⟩
    have : 65535 < n.val := by scalar_tac
    simp only [show (65535#u16).val = 65535 from rfl]; omega
  · refine ⟨UScalar.cast .U16 n, by simp only [h, ↓reduceIte], ?_⟩
    have hle : n.val ≤ 65535 := by scalar_tac
    have hc : (UScalar.cast .U16 n).val = n.val := by
      rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by simp; omega)
    omega

/-- `claim`: a length above the route's largest payload is refused with `InvalidArgument`.
Otherwise the lease table reserves a slot, updates `peak_in_use` (or `reserve_exhausted` on
`ResourceExhausted`), and wipes the granted slot: all zero, with no metadata. -/
theorem claim_spec (lb : LB S B N M) (h : frame.RouteHandle) (maxLen : U32) (len : Usize) :
    ∃ r, loopback.Loopback.impl.claim lb h maxLen len = ok r ∧
      if maxLen.val < len.val then r = (.Err (codeOf .InvalidArgument), lb)
      else ∃ c : U32, c.val = len.val ∧ ∃ rr lt, lease.LeaseTable.impl.reserve lb.lanes h c = ok (rr, lt) ∧
        match rr with
        | .Ok res => ∃ pi, r = (.Ok res, wiped { lb with lanes := lt, peak_in_use := pi } (UScalar.cast .Usize res.slot))
        | .Err x => ∃ re, r = (.Err x, { lb with reserve_exhausted := re }) := by
  unfold loopback.Loopback.impl.claim
  simp only [bind_ok, lift]
  have hcm := cast_u32_usize maxLen
  by_cases hl : len > UScalar.cast .Usize maxLen
  · have : maxLen.val < len.val := by scalar_tac
    exact ⟨(.Err (codeOf .InvalidArgument), lb), by simp [hl, status_eq], by simp [this]⟩
  · have hle : ¬ maxLen.val < len.val := by scalar_tac
    have hc : (UScalar.cast .U32 len).val = len.val := by
      apply cast_usize_u32; have := maxLen.hBounds; scalar_tac
    obtain ⟨rr, lt, hres, hp⟩ := reserve_spec lb.lanes h (UScalar.cast .U32 len)
    simp only [hl, hle, ↓reduceIte, hres, bind_ok, uncurry_apply_pair]
    cases rr with
    | Ok res =>
      obtain ⟨fs, hfs, -⟩ := free_slots_spec lt
      obtain ⟨in_use, hcl, -⟩ := clamp_u16_spec (core.num.Usize.saturating_sub S fs)
      let pi := if in_use > lb.peak_in_use then in_use else lb.peak_in_use
      refine ⟨(.Ok res, wiped { lb with lanes := lt, peak_in_use := pi } (UScalar.cast .Usize res.slot)),
        ?_, _, hc, _, _, hres, pi, rfl⟩
      simp only [hfs, hcl, tx_slot_spec, bind_ok]
      by_cases hgt : in_use > lb.peak_in_use <;> simp [hgt, pi, wipe_spec]
    | Err x =>
      obtain ⟨rfl, -⟩ := hp
      obtain ⟨b, hb, -⟩ := status_code_eq_iff x (codeOf .ResourceExhausted)
      have hre : status.UStatusCode.impl.RESOURCE_EXHAUSTED = ok (codeOf .ResourceExhausted) := by
        simp [status.UStatusCode.impl.RESOURCE_EXHAUSTED, status.UStatusCode.impl.from_code,
          status.UCode.impl.to_i32, codeOf]
      cases b with
      | true =>
        refine ⟨(.Err x, { lb with reserve_exhausted := core.num.U32.saturating_add lb.reserve_exhausted 1#u32 }),
          by simp [hre, hb], _, hc, _, _, hres, _, rfl⟩
      | false =>
        refine ⟨(.Err x, { lb with reserve_exhausted := lb.reserve_exhausted }),
          by simp [hre, hb], _, hc, _, _, hres, lb.reserve_exhausted, rfl⟩

/-- The reserved length of a frame: its payload length, zero when it is absent. -/
def frameLen (m : frame.FrameMeta N M) : Usize :=
  match m.payload_len with
  | none => 0#usize
  | some l => UScalar.cast .Usize l

theorem frameLen_val (m : frame.FrameMeta N M) :
    (frameLen m).val = (m.payload_len.map (·.val)).getD 0 := by
  unfold frameLen; cases m.payload_len <;> simp

/-- Route and direction take precedence over format and admission. Oversize
requests have exactly the first refusal of claim, before availability is tested.
The same-capacity slot receives the full admitted header. -/
theorem reserve_frame_spec (lb : LB S B N M) (h : frame.RouteHandle) (m : frame.FrameMeta N M) :
    ∃ r, loopback.Loopback.impl.reserve_frame lb h m = ok r ∧
      match sendRoute lb h with
      | .Err x => r = (.Err x, lb)
      | .Ok e => if ¬ Matches e m ∨ ¬ SendOK m then r = (.Err (codeOf .InvalidArgument), lb)
          else ∃ s rr lb1, SameFrame s m ∧ SendOK s ∧
            loopback.Loopback.impl.claim lb h e.max_payload_len (frameLen m) = ok (rr, lb1) ∧
            match rr with
            | .Err x => r = (.Err x, lb1)
            | .Ok res => r = (.Ok res,
                withMeta lb1 (UScalar.cast .Usize res.slot) s) := by
  unfold loopback.Loopback.impl.reserve_frame
  rw [sending_spec, bind_ok]
  cases sendRoute lb h with
  | Err x => exact ⟨_, rfl, rfl⟩
  | Ok e =>
    obtain ⟨b,hb,pb⟩ := matches_spec e m
    simp only [hb, bind_ok, frame_payload_len_spec,
      validate_for_send_spec, lift]
    by_cases hf : Matches e m
    swap
    · exact ⟨(.Err (codeOf .InvalidArgument), lb), by simp [pb,hf,status_eq], by simp [hf]⟩
    rw [pb.mpr hf]
    by_cases hv : SendOK m
    swap
    · exact ⟨(.Err (codeOf .InvalidArgument), lb), by simp [hv], by simp [hv]⟩
    obtain ⟨⟨rr,lb1⟩,hc,hp⟩ := claim_spec lb h e.max_payload_len (frameLen m)
    simp only [ite_eq_right (show ¬ (¬ Matches e m ∨ ¬ SendOK m) by simp [hf,hv]), ite_eq_left hv,
      ↓reduceIte]
    have hcm := cast_u32_usize e.max_payload_len
    by_cases hl : frameLen m > UScalar.cast .Usize e.max_payload_len
    · have hlt : e.max_payload_len.val < (frameLen m).val := by scalar_tac
      rw [ite_eq_left hlt] at hp
      obtain ⟨rfl,rfl⟩ := Prod.mk.inj hp
      have he : SameFrame (canonFrame (emptyFrame N M) m) m := SameFrame_canonFrame _ m
      have hv' : SendOK (canonFrame (emptyFrame N M) m) := he.admitted hv
      refine ⟨_, ?_, canonFrame (emptyFrame N M) m, _, _, he, hv', hc, rfl⟩
      cases hpm : m.payload_len <;> simp only [frameLen,hpm] at hl <;>
        simp only [bind_ok,hl,↓reduceIte,status_eq]
    · cases rr with
      | Err err =>
        have he : SameFrame (canonFrame (emptyFrame N M) m) m := SameFrame_canonFrame _ m
        have hv' : SendOK (canonFrame (emptyFrame N M) m) := he.admitted hv
        refine ⟨_, ?_, canonFrame (emptyFrame N M) m, _, _, he, hv', hc, rfl⟩
        cases hpm : m.payload_len <;> simp only [frameLen,hpm] at hl hc <;>
          simp only [bind_ok,hl,↓reduceIte,hc,uncurry_apply_pair,tx_slot_spec,set_meta_spec]
      | Ok res =>
        have he : SameFrame (writtenMeta lb1 (UScalar.cast .Usize res.slot) m) m :=
          SameFrame_canonFrame _ m
        have hv' : SendOK (writtenMeta lb1 (UScalar.cast .Usize res.slot) m) := he.admitted hv
        refine ⟨_, ?_, writtenMeta lb1 (UScalar.cast .Usize res.slot) m, _, _, he, hv', hc, rfl⟩
        cases hpm : m.payload_len <;> simp only [frameLen,hpm] at hl hc <;>
          simp only [bind_ok,hl,↓reduceIte,hc,uncurry_apply_pair,tx_slot_spec,set_meta_spec]

/-- This law requires no well-formedness or admission premise on the submitted frame. -/
theorem reserve_rejected (lb : LB S B N M) (h : frame.RouteHandle) (m : frame.FrameMeta N M)
    (bad : ¬ SendOK m) :
    loopback.Loopback.impl.reserve_frame lb h m =
      ok (.Err (match sendRoute lb h with
        | .Err e => e
        | .Ok _ => codeOf .InvalidArgument), lb) := by
  obtain ⟨r,hr,hp⟩ := reserve_frame_spec lb h m
  rw [hr]
  cases hs : sendRoute lb h <;> simp [hs,bad] at hp <;> simp [hp]

/-- A successful Owned grant binds presence separately from the byte capacity. -/
theorem reserve_room_spec (lb : LB S B N M) (h : frame.RouteHandle) (len : Option Usize) :
    loopback.Loopback.impl.reserve_room lb h len =
      (match sendRoute lb h with
      | .Err x => ok (.Err x, lb)
      | .Ok e => do
        let (r,b) ← loopback.Loopback.impl.claim lb h e.max_payload_len (len.getD 0#usize)
        match r with
        | .Err x => ok (.Err x,b)
        | .Ok t => ok (.Ok t, { b with
            owned_present := b.owned_present.set (UScalar.cast .Usize t.slot) len.isSome })) := by
  unfold loopback.Loopback.impl.reserve_room
  rw [sending_spec, bind_ok]
  cases sendRoute lb h with
  | Err e => rfl
  | Ok e =>
    obtain ⟨⟨r,b⟩,hc,-⟩ := claim_spec lb h e.max_payload_len (len.getD 0#usize)
    cases hlen : len <;> simp only [hlen,Option.getD] at hc <;>
      simp only [Option.getD,bind_ok,hc,uncurry_apply_pair]
    all_goals
      cases r with
      | Err x => rfl
      | Ok t =>
        simp only [tx_slot_spec, lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
          core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq,
          is_some_eq]
        cases hx : (Array.to_slice b.owned_present).val[(UScalar.cast .Usize t.slot).val]? with
        | none =>
          have hn : b.owned_present.val[(UScalar.cast .Usize t.slot).val]? = none := by simpa [Array.to_slice] using hx
          simp only [uncurry_apply_pair, hx, from_slice_same, array_set_out _ _ _ hn]
        | some x => simp only [uncurry_apply_pair, hx, from_slice_set]

/-! ## Writing in place -/

theorem setSlice_front {α} [Inhabited α] (l b : List α) (h : b.length ≤ l.length) :
    l.setSlice! 0 b = b ++ l.drop b.length := by
  unfold List.setSlice!
  simp only [List.take_zero, List.nil_append, Nat.zero_add, Nat.sub_zero]
  rw [Nat.min_eq_left h, List.take_of_length_le (le_refl _)]

/-- What `slot_mut` lends for a live reservation: exactly the first `capacity` bytes of its slot.
The write goes back to those bytes and touches nothing else. -/
theorem writable_spec (lb : LB S B N M) (res : lease.TxReservation) :
    ∃ sr back, loopback.Loopback.impl.writable lb res = ok (sr, back) ∧
      (∀ x, (back x).lanes = lb.lanes ∧ (back x).metas = lb.metas ∧
        (back x).meta_present = lb.meta_present ∧ (back x).routes = lb.routes) ∧
      match liveTx lb.lanes res with
      | none => sr = .Err (codeOf .FailedPrecondition) ∧ ∀ x, back x = lb
      | some c => ∀ slot, lb.slots.val[res.slot.val]? = some slot → c.capacity.val ≤ B.val →
          ∃ b, sr = .Ok b ∧ b.val = slot.bytes.val.take c.capacity.val ∧
            ∀ b' : Slice U8, b'.val.length = c.capacity.val →
              ∃ slot', (back (.Ok b')).slots.val = lb.slots.val.set res.slot.val slot' ∧
                slot'.bytes.val = b'.val ++ slot.bytes.val.drop c.capacity.val := by
  unfold loopback.Loopback.impl.writable
  rw [reserved_spec, bind_ok]
  cases hl : liveTx lb.lanes res with
  | none => exact ⟨_, _, rfl, fun _ => ⟨rfl, rfl, rfl, rfl⟩, rfl, fun _ => rfl⟩
  | some c =>
    simp only [lift, Array.to_slice_mut, bind_ok, tx_slot_spec, uncurry_apply_pair,
      core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize]
    cases hs : (Array.to_slice lb.slots).val[res.slot.val]? with
    | none =>
      have hs' : lb.slots.val[res.slot.val]? = none := by simpa [Array.to_slice] using hs
      simp only [status_eq, bind_ok]
      exact ⟨_, _, rfl, fun _ => ⟨rfl, rfl, rfl, rfl⟩, fun slot h => by rw [hs'] at h; cases h⟩
    | some slot =>
      have hs' : lb.slots.val[res.slot.val]? = some slot := by simpa [Array.to_slice] using hs
      have hlen : (Array.to_slice slot.bytes).length = B.val := by simp [Array.to_slice, Slice.length]
      simp only [core.slice.index.SliceIndexRangeToUsizeSlice.get_mut, hlen,
        cast_u32_usize]
      by_cases hc : c.capacity.val ≤ B.val
      · simp only [hc, ↓reduceIte, bind_ok, uncurry_apply_pair]
        refine ⟨_, _, rfl, fun _ => ⟨rfl, rfl, rfl, rfl⟩, ?_⟩
        intro sl hsl _
        rw [hs'] at hsl; cases hsl
        refine ⟨_, rfl, by simp [Array.to_slice, List.slice], ?_⟩
        intro b' hb'
        have hb2 : b'.length = (UScalar.cast .Usize c.capacity).val := by
          rw [cast_u32_usize]; exact hb'
        refine ⟨⟨Array.from_slice slot.bytes
          (.from ((Array.to_slice slot.bytes).val.setSlice! 0 b'.val) (by
            have := B.hBounds; simp [Array.to_slice]; scalar_tac))⟩, ?_, ?_⟩
        · simp only [hb2, ↓reduceDIte, from_slice_set, Array.set_val_eq, cast_u32_usize]
        · have h1 : b'.val.length ≤ slot.bytes.val.length := by rw [hb', array_len]; exact hc
          have h2 : c.capacity.val + (B.val - c.capacity.val) = B.val := by omega
          simp [Array.from_slice, Array.to_slice, setSlice_front _ _ h1, hb', h2]
      · simp only [hc, ↓reduceIte, bind_ok, uncurry_apply_pair]
        simp only [status_eq, bind_ok]
        exact ⟨_, _, rfl, fun _ => ⟨rfl, rfl, rfl, rfl⟩, fun _ _ h => absurd h (by simp)⟩

/-! ## Aborting and committing -/

/-- `give_up` (`abort`): exactly `LeaseTable::abort`, and a slot that was given up is wiped. A
refusal changes nothing. -/
theorem give_up_spec (lb : LB S B N M) (res : lease.TxReservation) :
    ∃ rr lt, lease.LeaseTable.impl.abort lb.lanes res = ok (rr, lt) ∧
      loopback.Loopback.impl.give_up lb res = ok (rr, match rr with
        | .Ok _ => wiped { lb with lanes := lt } (UScalar.cast .Usize res.slot)
        | .Err _ => lb) := by
  unfold loopback.Loopback.impl.give_up
  obtain ⟨rr, lt, ha, hp⟩ := abort_spec lb.lanes res
  refine ⟨rr, lt, ha, ?_⟩
  simp only [tx_slot_spec, bind_ok, lift, ha, uncurry_apply_pair]
  cases hl : liveTx lb.lanes res with
  | none => rw [hl] at hp; obtain ⟨rfl, rfl⟩ := hp; rfl
  | some c => rw [hl] at hp; obtain ⟨rfl, -⟩ := hp; simp only [wipe_spec, bind_ok]

/-- `seal` checks sizing admission; `SendOK` is preserved from slot admission under `Wf`. -/
def SealOK (z : frame.PayloadSizing) (m : frame.FrameMeta N M) (w : Option U32) : Prop :=
  Admits z m.payload_len w

theorem admits_preserves_sendOK {z : frame.PayloadSizing} {m : frame.FrameMeta N M} {w : Option U32}
    (hs : SendOK m) (ha : Admits z m.payload_len w) : SendOK { m with payload_len := w } := by
  have hp : w.isSome = m.payload_len.isSome := by
    cases he : m.payload_len <;> cases w <;> simp [he, Admits] at ha ⊢
  change UPProtocol.Basics.valid _ w.isSome = true
  rw [hp]; exact hs

/-- `seal`: an admitted length is stored in the slot's metadata without re-running
`validate_for_send`. Nothing changes when the length is not admitted or no metadata is present. -/
theorem seal_spec (lb : LB S B N M) (i : Usize) (z : frame.PayloadSizing) (w : Option U32) :
    (∀ m, slotMeta lb i.val = some m → SealOK z m w →
      loopback.Loopback.impl.seal lb i z true w =
        ok (true, { lb with metas := lb.metas.set i { m with payload_len := w } })) ∧
    ((∀ m, slotMeta lb i.val = some m → ¬ SealOK z m w) →
      loopback.Loopback.impl.seal lb i z true w = ok (false, lb)) := by
  have same : ∀ x, lb.metas.val[i.val]? = some x → lb.metas.set i x = lb.metas := by
    intro x hx
    apply Std.Array.ext
    rw [Array.set_val_eq]
    obtain ⟨hb, hv⟩ := List.getElem?_eq_some_iff.mp hx
    rw [← hv]; exact List.set_getElem_self hb
  unfold loopback.Loopback.impl.seal slotMeta
  simp only [lift, bind_ok, array_get_eq]
  cases hp : lb.meta_present.val[i.val]? with
  | none =>
    exact ⟨fun m hm => by simp at hm, fun _ => rfl⟩
  | some p =>
    cases p with
    | false =>
      exact ⟨fun m hm => by simp at hm, fun _ => rfl⟩
    | true =>
      simp only [↓reduceIte, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
        core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair,
        show (Array.to_slice lb.metas).val = lb.metas.val from by simp [Array.to_slice]]
      cases h : lb.metas.val[i.val]? with
      | none =>
        exact ⟨fun m hm => by simp at hm, fun _ => by simp only [from_slice_same]⟩
      | some m =>
        obtain ⟨h1, h2⟩ := record_written_spec m z w
        constructor
        · intro m' hm ha
          simp only [Option.some.injEq] at hm; subst hm
          simp only [h1 ha, bind_ok, uncurry_apply_pair, core.result.Result.is_ok, from_slice_set]
        · intro hn
          have hbad : ¬ Admits z m.payload_len w := fun hw => hn m rfl hw
          simp only [h2 hbad, bind_ok, uncurry_apply_pair, core.result.Result.is_ok,
            from_slice_set, same _ h]

/-- Check the actual stored header, independently of how the writer was obtained. -/
theorem matches_slot_spec (lb : LB S B N M) (e : loopback.RouteEntry) (i : Usize) :
    ∃ b, loopback.Loopback.impl.matches_slot lb e i = ok b ∧
      (b = true ↔ ∃ m, slotMeta lb i.val = some m ∧ Matches e m) := by
  simp only [loopback.Loopback.impl.matches_slot, slotMeta, lift, bind_ok, array_get_eq]
  cases lb.meta_present.val[i.val]? with
  | none => exact ⟨_, rfl, by simp⟩
  | some p =>
    cases lb.metas.val[i.val]? with
    | none => exact ⟨_, rfl, by simp⟩
    | some m =>
      cases p with
      | false => exact ⟨_, rfl, by simp⟩
      | true => simpa using matches_spec e m

theorem seal_mismatch (lb : LB S B N M) (i : Usize) (z : frame.PayloadSizing) (w : Option U32) :
    loopback.Loopback.impl.seal lb i z false w = ok (false, lb) := by
  simp only [loopback.Loopback.impl.seal, lift, bind_ok, array_get_eq]
  cases lb.meta_present.val[i.val]? with
  | none => rfl
  | some p => cases p <;> rfl

def CanPublish (e : loopback.RouteEntry) (m : frame.FrameMeta N M) (w : Option U32) : Prop :=
  Matches e m ∧ SealOK e.sizing m w

/-- The committed length: zero for an absent payload. -/
def writtenLen (w : Option U32) : U32 := w.getD 0#u32

/-- The loopback after `LeaseTable::commit` answered `rr`: the sealed metadata on success, a wiped
slot on a refusal. -/
def afterCommit (lb : LB S B N M) (lt : lease.LeaseTable S) (i : Usize) (m : frame.FrameMeta N M)
    (rr : core.result.Result Unit transport.CommitRefused) : LB S B N M :=
  match rr with
  | .Ok _ => { lb with lanes := lt, metas := lb.metas.set i m }
  | .Err _ => wiped { lb with lanes := lt } i

/-- `publish` (`commit` of the zero-copy core). A stale or foreign reservation is refused with
nothing changed. On a closed route (`NotFound`), and for a length that is not admitted
(`InvalidArgument`), the reservation is given up. Otherwise the written length is recorded in the
metadata and the lanes are exactly `LeaseTable::commit`; its refusal wipes the slot. On a receiving
route, **the payload bytes are never touched by a successful commit.** On a `SendOnly` route (no
local receiver), a successful commit immediately discards and wipes the slot. -/
theorem publish_spec (lb : LB S B N M) (res : lease.TxReservation) (w : Option U32) :
    ∃ r, loopback.Loopback.impl.publish lb res w = ok r ∧
      match liveTx lb.lanes res with
      | none => r = (.Err (rejectTx lb.lanes.origin res), lb)
      | some c =>
        match openRoute lb c.route with
        | none => r.1 = .Err (notExposed (codeOf .NotFound)) ∧
            loopback.Loopback.impl.give_up lb res = ok (.Ok (), r.2)
        | some e =>
          ((∀ m, slotMeta lb res.slot.val = some m →
              ¬ CanPublish e m w) →
            r.1 = .Err (notExposed (codeOf .InvalidArgument)) ∧
              loopback.Loopback.impl.give_up lb res = ok (.Ok (), r.2)) ∧
          (∀ m, slotMeta lb res.slot.val = some m → CanPublish e m w →
            ∃ rr lt, lease.LeaseTable.impl.commit lb.lanes res (writtenLen w) = ok (rr, lt) ∧
              if rr = .Ok () ∧ (directionAllows e.direction).2 = false then
                ∃ d lt', lease.LeaseTable.impl.discard lt res.slot c.route = ok (d, lt') ∧
                  r = (.Ok (), wiped { lb with lanes := lt' } (UScalar.cast .Usize res.slot))
              else
                r = (rr, afterCommit lb lt (UScalar.cast .Usize res.slot) { m with payload_len := w } rr)) := by
  unfold loopback.Loopback.impl.publish
  rw [reserved_spec, bind_ok]
  obtain ⟨ar, lta, hab, hgu⟩ := give_up_spec lb res
  cases hl : liveTx lb.lanes res with
  | none => exact ⟨_, by simp [table_origin_spec, reject_tx_spec], rfl⟩
  | some c =>
    have hok : ar = .Ok () := by
      obtain ⟨rr, lt, ha, hp⟩ := abort_spec lb.lanes res
      rw [hab] at ha; simp only [ok.injEq, Prod.mk.injEq] at ha; obtain ⟨rfl, rfl⟩ := ha
      rw [hl] at hp; exact hp.1
    subst hok
    dsimp only at hgu
    simp only [tx_slot_spec, lift, bind_ok, route_spec, uncurry_apply_pair]
    cases ho : openRoute lb c.route with
    | none =>
      simp only [hgu, bind_ok, uncurry_apply_pair, not_exposed_spec]
      exact ⟨_, rfl, rfl, rfl⟩
    | some e =>
      obtain ⟨b,hb,pm⟩ := matches_slot_spec lb e (UScalar.cast .Usize res.slot)
      rw [cast_u32_usize] at pm
      simp only [hb, allows_receive_spec, bind_ok]
      obtain ⟨h1, h2⟩ := seal_spec lb (UScalar.cast .Usize res.slot) e.sizing w
      rw [cast_u32_usize] at h1 h2
      by_cases ha : ∃ m, slotMeta lb res.slot.val = some m ∧ CanPublish e m w
      · obtain ⟨m, hm, ha⟩ := ha
        have hpres : lb.meta_present.val[(UScalar.cast .Usize res.slot : Usize).val]? = some true := by
          rw [cast_u32_usize]
          unfold slotMeta at hm
          cases hp : lb.meta_present.val[res.slot.val]? with
          | none => rw [hp] at hm; cases hm
          | some b => cases b with | false => rw [hp] at hm; cases hm | true => rfl
        have hm_at : lb.metas.val.getD (UScalar.cast .Usize res.slot : Usize).val (emptyFrame N M) = m := by
          rw [cast_u32_usize]
          unfold slotMeta at hm
          rw [cast_u32_usize] at hpres
          cases hmg : lb.metas.val[res.slot.val]? with
          | none => simp [hpres, hmg] at hm
          | some m0 =>
            simp only [hpres, hmg, Option.some.injEq] at hm
            subst hm
            rw [List.getD_eq_getElem?_getD, hmg]; rfl
        have hidx_lt : (UScalar.cast .Usize res.slot : Usize).val < lb.metas.val.length := by
          rw [array_len]
          have : (UScalar.cast .Usize res.slot : Usize).val < lb.meta_present.val.length :=
            (List.getElem?_eq_some_iff.mp hpres).1
          rw [array_len] at this; exact this
        obtain ⟨rr, lt, hc, -⟩ := commit_spec lb.lanes res (writtenLen w)
        have hws : ∀ (t : lease.LeaseTable S),
            wiped (S := S) (B := B)
              { lb with lanes := t, metas := lb.metas.set (UScalar.cast .Usize res.slot) { m with payload_len := w } }
              (UScalar.cast .Usize res.slot) = wiped { lb with lanes := t } (UScalar.cast .Usize res.slot) := by
          intro t; unfold wiped clearedMetas
          simp only [hpres, ↓reduceIte, loopback.Loopback.mk.injEq, true_and, and_true]
          apply Std.Array.ext
          simp only [Array.set_val_eq, List.set_set, hm_at]
          have hset : (lb.metas.val.set (UScalar.cast .Usize res.slot : Usize).val { m with payload_len := w }).getD
              (UScalar.cast .Usize res.slot : Usize).val (emptyFrame N M) = { m with payload_len := w } := by
            rw [List.getD_eq_getElem?_getD, List.getElem?_set_self hidx_lt]; rfl
          rw [hset]; rfl
        rw [pm.mpr ⟨m,hm,ha.1⟩]
        simp only [h1 m hm ha.2, bind_ok, uncurry_apply_pair, ↓reduceIte]
        cases rr with
        | Ok u =>
          cases u
          cases hdir : (directionAllows e.direction).2 with
          | false =>
            obtain ⟨d, lt', hd, -⟩ := discard_spec lt res.slot c.route
            refine ⟨(.Ok (), wiped { lb with lanes := lt' } (UScalar.cast .Usize res.slot)), ?_,
              fun hn => absurd ha (hn m hm), fun m' hm' _ => ?_⟩
            · cases w <;> simp only [writtenLen, Option.getD_none, Option.getD_some] at hc <;>
                simp only [bind_ok, hc, uncurry_apply_pair, Bool.false_eq_true, ↓reduceIte, hd, wipe_spec, hws]
            · rw [hm] at hm'; simp only [Option.some.injEq] at hm'; subst hm'
              refine ⟨.Ok (), lt, hc, ?_⟩
              simp only [and_self, ↓reduceIte]
              exact ⟨d, lt', hd, rfl⟩
          | true =>
            refine ⟨(.Ok (), afterCommit lb lt (UScalar.cast .Usize res.slot) { m with payload_len := w } (.Ok ())), ?_,
              fun hn => absurd ha (hn m hm), fun m' hm' _ => ?_⟩
            · cases w <;> simp only [writtenLen, Option.getD_none, Option.getD_some] at hc <;>
                simp only [bind_ok, hc, uncurry_apply_pair, ↓reduceIte, afterCommit]
            · rw [hm] at hm'; simp only [Option.some.injEq] at hm'; subst hm'
              refine ⟨.Ok (), lt, hc, ?_⟩
              simp only [Bool.true_eq_false, and_false, ↓reduceIte]
        | Err err =>
          refine ⟨(.Err err, afterCommit lb lt (UScalar.cast .Usize res.slot) { m with payload_len := w } (.Err err)), ?_,
            fun hn => absurd ha (hn m hm), fun m' hm' _ => ?_⟩
          · cases w <;> simp only [writtenLen, Option.getD_none, Option.getD_some] at hc <;>
              simp only [bind_ok, hc, uncurry_apply_pair, wipe_spec, hws, afterCommit]
          · rw [hm] at hm'; simp only [Option.some.injEq] at hm'; subst hm'
            refine ⟨.Err err, lt, hc, ?_⟩
            simp only [reduceCtorEq, false_and, ↓reduceIte]
      · push Not at ha
        have denied : loopback.Loopback.impl.seal lb (UScalar.cast .Usize res.slot) e.sizing b w =
            ok (false,lb) := by
          cases b
          · exact seal_mismatch _ _ _ _
          obtain ⟨m,hm,hmatch⟩ := pm.mp rfl
          apply h2
          intro m' hm' valid
          rw [hm] at hm'
          cases hm'
          exact ha m hm ⟨hmatch,valid⟩
        simp only [denied, bind_ok, uncurry_apply_pair, Bool.false_eq_true, ↓reduceIte, hgu, status_eq,not_exposed_spec]
        exact ⟨_, rfl, fun _ => ⟨rfl, rfl⟩, fun m hm hh => absurd hh (ha m hm)⟩

/-! ## Loans -/

/-- `take` (`try_receive`): the refusals of the route and its direction, and otherwise exactly
`LeaseTable::take_ready`. Only `lanes` changes. -/
theorem take_spec (lb : LB S B N M) (h : frame.RouteHandle) (mark : frame.DrainMark) :
    ∃ r, loopback.Loopback.impl.take lb h mark = ok r ∧
      match openRoute lb h with
      | none => r = (.Err (codeOf .NotFound), lb)
      | some e => if (directionAllows e.direction).2 = true then
            ∃ o lt, lease.LeaseTable.impl.take_ready lb.lanes h mark = ok (o, lt) ∧
              r = (.Ok o, { lb with lanes := lt })
          else r = (.Err (codeOf .FailedPrecondition), lb) := by
  unfold loopback.Loopback.impl.take
  rw [route_spec, bind_ok]
  cases openRoute lb h with
  | none => exact ⟨_, rfl, rfl⟩
  | some e =>
    simp only [allows_receive_spec, bind_ok]
    cases hd : (directionAllows e.direction).2 with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, status_eq, bind_ok]
      exact ⟨_, rfl, rfl⟩
    | true =>
      obtain ⟨o, lt, ht, -⟩ := take_ready_spec lb.lanes h mark
      simp only [↓reduceIte, ht, bind_ok, uncurry_apply_pair]
      exact ⟨_, rfl, o, lt, rfl, rfl⟩

/-- `described` (`lease_meta`): the metadata of a live loan's slot. -/
theorem described_spec (lb : LB S B N M) (loan : lease.RxLease) :
    loopback.Loopback.impl.described lb loan =
      ok (match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | none => .Err (codeOf .FailedPrecondition)
          | some _ => match slotMeta lb loan.slot.val with
            | some m => .Ok m
            | none => .Err (codeOf .Internal)) := by
  unfold loopback.Loopback.impl.described slotMeta
  rw [ready_len_spec, bind_ok]
  cases liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rfl
  | some c =>
    simp only [lift, bind_ok, array_get_eq, rx_slot_spec, cast_u32_usize, status_eq]
    cases lb.meta_present.val[loan.slot.val]? with
    | none => rfl
    | some p =>
      cases lb.metas.val[loan.slot.val]? with
      | none => cases p <;> rfl
      | some m => cases p <;> rfl

/-- `readable` (`view`): an absent payload is `None`. A present one is exactly the first
`payload_len` bytes of the slot, so an empty payload is `Some(&[])`. -/
theorem readable_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ r, loopback.Loopback.impl.readable lb loan = ok r ∧
      match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
      | none => r = .Err (codeOf .FailedPrecondition)
      | some _ => match slotMeta lb loan.slot.val with
        | some m => match m.payload_len with
          | none => r = .Ok none
          | some l => ∀ slot, lb.slots.val[loan.slot.val]? = some slot → l.val ≤ B.val →
              ∃ b, r = .Ok (some b) ∧ b.val = slot.bytes.val.take l.val
        | none => r = .Err (codeOf .Internal) := by
  unfold loopback.Loopback.impl.readable
  rw [described_spec, bind_ok]
  cases liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨_, rfl, rfl⟩
  | some c =>
    cases slotMeta lb loan.slot.val with
    | none => exact ⟨_, rfl, rfl⟩
    | some m =>
      simp only [frame_payload_len_spec, bind_ok]
      cases m.payload_len with
      | none => exact ⟨_, rfl, rfl⟩
      | some l =>
        simp only [lift, bind_ok, array_get_eq, rx_slot_spec, cast_u32_usize, status_eq]
        cases hs : lb.slots.val[loan.slot.val]? with
        | none => exact ⟨_, rfl, fun slot h => by simp at h⟩
        | some slot =>
          have hlen : (Array.to_slice slot.bytes).length = B.val := by simp [Array.to_slice, Slice.length]
          simp only [core.slice.Slice.get, core.slice.index.SliceIndexRangeToUsizeSlice.get, cast_u32_usize, hlen]
          by_cases hl : l.val ≤ B.val
          · simp only [hl, ↓reduceIte, bind_ok]
            refine ⟨_, rfl, fun sl hsl _ => ?_⟩
            cases hsl
            exact ⟨_, rfl, by simp [Array.to_slice, List.slice]⟩
          · simp only [hl, ↓reduceIte, bind_ok]
            exact ⟨_, rfl, fun _ _ h => absurd h (by simp)⟩

/-- `give_back` (`return_loan`): exactly `LeaseTable::release`, and a returned slot is wiped. -/
theorem give_back_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ rr lt, lease.LeaseTable.impl.release lb.lanes loan = ok (rr, lt) ∧
      loopback.Loopback.impl.give_back lb loan = ok (rr, match rr with
        | .Ok _ => wiped { lb with lanes := lt } (UScalar.cast .Usize loan.slot)
        | .Err _ => lb) := by
  unfold loopback.Loopback.impl.give_back
  obtain ⟨rr, lt, ha, hp⟩ := release_spec lb.lanes loan
  refine ⟨rr, lt, ha, ?_⟩
  simp only [rx_slot_spec, bind_ok, lift, ha, uncurry_apply_pair]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rw [hl] at hp; obtain ⟨rfl, rfl⟩ := hp; rfl
  | some c => rw [hl] at hp; obtain ⟨rfl, -⟩ := hp; simp only [wipe_spec, bind_ok]

/-- `receive_copy` (`try_receive` of the classic and owned cores): the oldest frame is loaned and
copied out by `copy_frame`. After a copy the loan is given back. After a refusal the frame is put
back at its place in the queue, so nothing is lost. -/
theorem receive_copy_spec (lb : LB S B N M) (h : frame.RouteHandle) (mark : frame.DrainMark)
    (mo : frame.FrameMeta N M) (po : Slice U8) :
    ∃ r, loopback.Loopback.impl.receive_copy lb h mark mo po = ok r ∧
      ∃ t lb1, loopback.Loopback.impl.take lb h mark = ok (t, lb1) ∧
        match t with
        | .Err e => r = (.Err e, lb1, mo, po)
        | .Ok none => r = (.Ok .Empty, lb1, mo, po)
        | .Ok (some loan) => ∃ v d c, loopback.Loopback.impl.readable lb1 loan = ok v ∧
            loopback.Loopback.impl.described lb1 loan = ok d ∧
            transport.copy_frame v d mo po = ok c ∧
            match c.1 with
            | .Ok f => ∃ rr lb2, loopback.Loopback.impl.give_back lb1 loan = ok (rr, lb2) ∧
                r = ((match rr with | .Ok _ => .Ok f | .Err e => .Err e.status), lb2, c.2.1, c.2.2)
            | .Err e => ∃ u lt, lease.LeaseTable.impl.unloan lb1.lanes loan = ok (u, lt) ∧
                r = (.Err e, { lb1 with lanes := lt }, c.2.1, c.2.2) := by
  unfold loopback.Loopback.impl.receive_copy
  obtain ⟨⟨t, lb1⟩, ht, -⟩ := take_spec lb h mark
  simp only [ht, bind_ok, uncurry_apply_pair]
  rcases t with _ | e
  swap
  · exact ⟨_, rfl, _, _, rfl, rfl⟩
  rename_i o
  cases o with
  | none => exact ⟨_, rfl, _, _, rfl, rfl⟩
  | some loan =>
    obtain ⟨v, hv, -⟩ := readable_spec lb1 loan
    have hd := described_spec lb1 loan
    generalize (match liveCell lb1.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | none => core.result.Result.Err (codeOf .FailedPrecondition)
          | some _ => match slotMeta lb1 loan.slot.val with
            | some m => .Ok m
            | none => .Err (codeOf .Internal)) = d at hd
    obtain ⟨⟨c, m1, p1⟩, hc, -⟩ := copy_frame_spec v d mo po
    simp only [hv, hd, bind_ok, hc, uncurry_apply_pair]
    cases c with
    | Ok f =>
      obtain ⟨rr, lt, -, hg⟩ := give_back_spec lb1 loan
      cases rr with
      | Ok u => exact ⟨_, by simp only [hg, bind_ok, uncurry_apply_pair], _, _, rfl, v, d, _, hv, hd, hc, _, _, hg, rfl⟩
      | Err e => exact ⟨_, by simp only [hg, bind_ok, uncurry_apply_pair, return_status_spec], _, _, rfl, v, d, _, hv, hd, hc, _, _, hg, rfl⟩
    | Err e =>
      obtain ⟨u, lt, hu, -⟩ := unloan_spec lb1.lanes loan
      exact ⟨_, by simp only [hu, bind_ok, uncurry_apply_pair], _, _, rfl, v, d, _, hv, hd, hc, _, _, hu, rfl⟩

private theorem slice_all_zero_loop_unfold (bytes : Slice U8) (diff : U8) (idx : Usize) :
    loopback.slice_all_zero_loop bytes diff idx =
      (do
        let r ← loopback.slice_all_zero_loop.body bytes diff idx
        match r with
        | .cont (d1, i1) => loopback.slice_all_zero_loop bytes d1 i1
        | .done res => ok res) := by
  rw [loopback.slice_all_zero_loop, loop.eq_1]
  congr 1; funext r; cases r with
  | cont x => cases x; rfl
  | done v => rfl

private theorem u8_or_eq_zero (x y : U8) : (x ||| y) = 0#u8 ↔ x = 0#u8 ∧ y = 0#u8 := by
  constructor
  · intro h
    have hbv : x.bv ||| y.bv = 0#8 := congrArg UScalar.bv h
    have hx : x.bv = 0#8 := by
      apply BitVec.eq_of_getLsbD_eq; intro i hi
      have := congrArg (fun b => b.getLsbD i) hbv
      simp only [BitVec.getLsbD_or, BitVec.getLsbD_zero, Bool.or_eq_false_iff] at this
      simpa [BitVec.getLsbD_zero] using this.1
    have hy : y.bv = 0#8 := by
      apply BitVec.eq_of_getLsbD_eq; intro i hi
      have := congrArg (fun b => b.getLsbD i) hbv
      simp only [BitVec.getLsbD_or, BitVec.getLsbD_zero, Bool.or_eq_false_iff] at this
      simpa [BitVec.getLsbD_zero] using this.2
    exact ⟨UScalar.eq_of_val_eq (congrArg BitVec.toNat hx),
      UScalar.eq_of_val_eq (congrArg BitVec.toNat hy)⟩
  · rintro ⟨rfl, rfl⟩
    rfl

/-- `loopback::slice_all_zero` checks every byte in `bytes[start..]` without panicking or mutating. -/
theorem slice_all_zero_spec (bytes : Slice U8) (start : Usize) :
    ∃ b, loopback.slice_all_zero bytes start = ok b ∧
      (b = true ↔ ∀ j, start.val ≤ j → j < bytes.val.length → bytes.val[j]? = some 0#u8) := by
  have hlen_le : bytes.val.length ≤ Usize.max := slice_len_le_max bytes
  have hloop : ∀ k (diff : U8) (idx : Usize),
      idx.val + k = bytes.val.length →
      ∃ b, loopback.slice_all_zero_loop bytes diff idx = ok b ∧
        (b = true ↔ diff = 0#u8 ∧ ∀ j, idx.val ≤ j → j < bytes.val.length → bytes.val[j]? = some 0#u8) := by
    intro k
    induction k with
    | zero =>
      intro diff idx hidx
      rw [slice_all_zero_loop_unfold]; unfold loopback.slice_all_zero_loop.body
      have hge : ¬ idx < Slice.len bytes := fun h => by
        have := (UScalar.lt_equiv idx (Slice.len bytes)).mp h
        simp only [Slice.len_val, Slice.length] at this; omega
      simp only [hge, ↓reduceIte, bind_ok]
      exact ⟨decide (diff = 0#u8), rfl, by
        simp only [decide_eq_true_eq]
        exact ⟨fun h => ⟨h, fun j hj1 hj2 => by omega⟩, fun h => h.1⟩⟩
    | succ k ih =>
      intro diff idx hidx
      rw [slice_all_zero_loop_unfold]; unfold loopback.slice_all_zero_loop.body
      have hlt : idx < Slice.len bytes := (UScalar.lt_equiv idx (Slice.len bytes)).mpr (by
        simp only [Slice.len_val, Slice.length]; omega)
      have hbi : idx.val < bytes.val.length := by omega
      let idx1 : Usize := core.num.Usize.wrapping_add idx 1#usize
      have hidx1 : idx1.val = idx.val + 1 := by
        rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
      let byte := bytes.val[idx.val]'hbi
      let diff1 : U8 := diff ||| byte
      obtain ⟨b, hb, hiff⟩ := ih diff1 idx1 (by omega)
      refine ⟨b, ?_, ?_⟩
      · simp only [hlt, ↓reduceIte, lift, bind_ok, core.slice.Slice.get,
          core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbi]
        simpa [idx1, diff1, byte] using hb
      · rw [hiff, u8_or_eq_zero]
        constructor
        · rintro ⟨⟨hd, hbyte⟩, hrest⟩
          refine ⟨hd, fun j hj1 hj2 => ?_⟩
          by_cases hjeq : j = idx.val
          · subst hjeq; exact (List.getElem?_eq_getElem hbi).trans (congrArg some hbyte)
          · exact hrest j (by omega) hj2
        · rintro ⟨hd, hall⟩
          have h0 := hall idx.val (Nat.le_refl _) hbi
          rw [List.getElem?_eq_getElem hbi, Option.some.injEq] at h0
          exact ⟨⟨hd, h0⟩, fun j hj1 hj2 => hall j (by omega) hj2⟩
  unfold loopback.slice_all_zero
  by_cases hle : start.val ≤ bytes.val.length
  · obtain ⟨b, hb, hiff⟩ := hloop (bytes.val.length - start.val) 0#u8 start (by omega)
    exact ⟨b, hb, hiff.trans ⟨fun h => h.2, fun h => ⟨rfl, h⟩⟩⟩
  · rw [slice_all_zero_loop_unfold]; unfold loopback.slice_all_zero_loop.body
    have hge : ¬ start < Slice.len bytes := fun h => by
      have := (UScalar.lt_equiv start (Slice.len bytes)).mp h
      simp only [Slice.len_val, Slice.length] at this; omega
    simp only [hge, ↓reduceIte, bind_ok]
    exact ⟨true, rfl, ⟨fun _ j hj1 hj2 => by omega, fun _ => rfl⟩⟩

/-- `Loopback::free_slot_is_wiped` inspects a free slot without mutating `lb` or panicking. -/
theorem free_slot_is_wiped_spec (lb : LB S B N M) (index : Usize) :
    ∃ b, loopback.Loopback.impl.free_slot_is_wiped lb index = ok b := by
  unfold loopback.Loopback.impl.free_slot_is_wiped lease.LeaseTable.impl.state
  simp only [lift, bind_ok, core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
  cases (Array.to_slice lb.lanes.cells).val[index.val]? with
  | none => simp only [bind_ok]; exact ⟨true, rfl⟩
  | some cell =>
    simp only [bind_ok]
    cases cell.state with
    | Reserved | Ready | Loaned => exact ⟨true, rfl⟩
    | Free =>
      cases (Array.to_slice lb.slots).val[index.val]? with
      | none => exact ⟨false, rfl⟩
      | some slot =>
        obtain ⟨pc, hpc, _⟩ := slice_all_zero_spec (Array.to_slice slot.bytes) 0#usize
        simp only [hpc, bind_ok]
        cases (Array.to_slice lb.meta_present).val[index.val]? with
        | none => exact ⟨false, rfl⟩
        | some present =>
          cases (Array.to_slice lb.metas).val[index.val]? with
          | none => exact ⟨false, rfl⟩
          | some entry =>
            have htok : ∃ o, attributes.owned.UAttributes.impl.token entry.attributes = ok o := by
              unfold attributes.owned.UAttributes.impl.token attributes.owned.UAttributes.impl.expose_token
                attributes.text.TokenSlot.impl.as_bytes attributes.text.BoundedText.impl.as_bytes
              split_ifs
              · simp only [lift, bind_ok, core.slice.Slice.get,
                  core.slice.index.SliceIndexRangeToUsizeSlice.get]
                split_ifs <;> (simp only [bind_ok]; exact ⟨_, rfl⟩)
              · exact ⟨none, rfl⟩
            have htp : ∃ o, attributes.owned.UAttributes.impl.traceparent entry.attributes = ok o := by
              unfold attributes.owned.UAttributes.impl.traceparent
              cases entry.attributes.traceparent with
              | none => exact ⟨none, rfl⟩
              | some text =>
                unfold attributes.trace.TraceParent.impl.as_bytes attributes.text.BoundedText.impl.as_bytes
                simp only [lift, bind_ok, core.slice.Slice.get,
                  core.slice.index.SliceIndexRangeToUsizeSlice.get]
                split_ifs <;> (simp only [bind_ok]; exact ⟨_, rfl⟩)
            obtain ⟨_, htok'⟩ := htok
            obtain ⟨_, htp'⟩ := htp
            have hite : ∀ {p : Prop} [Decidable p] {a b : Result Bool},
                (∃ x, a = ok x) → (∃ y, b = ok y) → ∃ z, (if p then a else b) = ok z := by
              intro p _ a b ha hb
              by_cases h : p
              · simpa [h] using ha
              · simpa [h] using hb
            have hsrc : ∃ o, attributes.owned.UAttributes.impl.source entry.attributes = ok o := by
              unfold attributes.owned.UAttributes.impl.source
              cases entry.attributes.source <;> exact ⟨_, rfl⟩
            have hsnk : ∃ o, attributes.owned.UAttributes.impl.sink entry.attributes = ok o := by
              unfold attributes.owned.UAttributes.impl.sink
              cases entry.attributes.sink <;> exact ⟨_, rfl⟩
            obtain ⟨_, hsrc'⟩ := hsrc
            obtain ⟨_, hsnk'⟩ := hsnk
            simp only [frame.FrameMeta.impl.attributes, frame.FrameMeta.impl.payload_len,
              frame.FrameMeta.impl.wire_format, attributes.owned.UAttributes.impl.kind,
              attributes.owned.UAttributes.impl.id, hsrc', hsnk',
              attributes.owned.UAttributes.impl.priority,
              attributes.owned.UAttributes.impl.ttl, attributes.owned.UAttributes.impl.permission_level,
              htok', attributes.owned.UAttributes.impl.request_id,
              attributes.owned.UAttributes.impl.commstatus, htp',
              attributes.owned.UAttributes.impl.encoding, bind_ok]
            repeat (first | exact ⟨_, rfl⟩ | apply hite)

private theorem verify_free_slots_wiped_loop_unfold (lb : LB S B N M) (clean : Bool) (idx : Usize) :
    loopback.Loopback.impl.verify_free_slots_wiped_loop lb clean idx =
      (do
        let r ← loopback.Loopback.impl.verify_free_slots_wiped_loop.body lb clean idx
        match r with
        | .cont (c1, i1) => loopback.Loopback.impl.verify_free_slots_wiped_loop lb c1 i1
        | .done res => ok res) := by
  rw [loopback.Loopback.impl.verify_free_slots_wiped_loop, loop.eq_1]
  congr 1; funext r; cases r with
  | cont x => cases x; rfl
  | done v => rfl

/-- `Loopback::verify_free_slots_wiped` checks every free slot in `0..S` without claiming or mutating. -/
theorem verify_free_slots_wiped_spec (lb : LB S B N M) :
    ∃ b, loopback.Loopback.impl.verify_free_slots_wiped lb = ok b ∧
      (b = true ↔ ∀ i : Usize, i.val < S.val → loopback.Loopback.impl.free_slot_is_wiped lb i = ok true) := by
  have hmax : S.val ≤ Usize.max := by scalar_tac
  have hloop : ∀ k (clean : Bool) (idx : Usize),
      idx.val + k = S.val →
      ∃ b, loopback.Loopback.impl.verify_free_slots_wiped_loop lb clean idx = ok b ∧
        (b = true ↔ clean = true ∧
          ∀ i : Usize, idx.val ≤ i.val → i.val < S.val →
            loopback.Loopback.impl.free_slot_is_wiped lb i = ok true) := by
    intro k
    induction k with
    | zero =>
      intro clean idx hidx
      rw [verify_free_slots_wiped_loop_unfold]
      unfold loopback.Loopback.impl.verify_free_slots_wiped_loop.body
      have hge : ¬ idx < S := fun h => by have := (UScalar.lt_equiv idx S).mp h; omega
      simp only [hge, ↓reduceIte, bind_ok]
      exact ⟨clean, rfl, ⟨fun h => ⟨h, fun i hi1 hi2 => by omega⟩, fun h => h.1⟩⟩
    | succ k ih =>
      intro clean idx hidx
      rw [verify_free_slots_wiped_loop_unfold]
      unfold loopback.Loopback.impl.verify_free_slots_wiped_loop.body
      have hlt : idx < S := (UScalar.lt_equiv idx S).mpr (by omega)
      let idx1 : Usize := core.num.Usize.wrapping_add idx 1#usize
      have hidx1 : idx1.val = idx.val + 1 := by
        rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
      obtain ⟨bi, hbi⟩ := free_slot_is_wiped_spec lb idx
      let clean1 : Bool := if bi then clean else false
      obtain ⟨b, hb, hiff⟩ := ih clean1 idx1 (by omega)
      refine ⟨b, ?_, ?_⟩
      · simp only [hlt, ↓reduceIte, hbi, bind_ok, lift]
        cases bi <;> simpa [idx1, clean1] using hb
      · rw [hiff]
        cases bi
        · simp only [clean1, Bool.false_eq_true, ↓reduceIte, false_and, false_iff, not_and]
          intro _ hall
          have := hall idx (Nat.le_refl _) (by omega)
          rw [hbi, ok.injEq] at this
          exact absurd this (by decide)
        · simp only [clean1, ↓reduceIte]
          constructor
          · rintro ⟨hc, hrest⟩
            refine ⟨hc, fun i hi1 hi2 => ?_⟩
            by_cases hieq : i.val = idx.val
            · have : i = idx := UScalar.eq_of_val_eq hieq
              subst this; exact hbi
            · exact hrest i (by omega) hi2
          · rintro ⟨hc, hall⟩
            exact ⟨hc, fun i hi1 hi2 => hall i (by omega) hi2⟩
  unfold loopback.Loopback.impl.verify_free_slots_wiped
  obtain ⟨b, hb, hiff⟩ := hloop S.val true 0#usize (by rw [show (0#usize).val = 0 from rfl]; omega)
  exact ⟨b, hb, hiff.trans ⟨fun h i hi => h.2 i (Nat.zero_le _) hi, fun h => ⟨rfl, fun i _ hi => h i hi⟩⟩⟩

/-- `Loopback::verify_loan_tail_wiped` checks that every byte past `written` in a live loan slot is zero. -/
theorem verify_loan_tail_wiped_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ b, loopback.Loopback.impl.verify_loan_tail_wiped lb loan = ok b := by
  unfold loopback.Loopback.impl.verify_loan_tail_wiped
  rw [ready_len_spec]
  simp only [bind_ok]
  cases liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨false, rfl⟩
  | some cell =>
    simp only [lift, bind_ok]
    split_ifs
    · exact ⟨false, rfl⟩
    · simp only [rx_slot_spec, bind_ok, core.slice.Slice.get,
        core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
      cases (Array.to_slice lb.slots).val[(UScalar.cast .Usize loan.slot).val]? with
      | none => exact ⟨false, rfl⟩
      | some slot =>
        obtain ⟨b, hb, _⟩ := slice_all_zero_spec (Array.to_slice slot.bytes) (UScalar.cast .Usize cell.len)
        exact ⟨b, hb⟩

end UpCoreTransport
