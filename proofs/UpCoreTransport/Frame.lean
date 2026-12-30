-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Lease
import UPProtocol.Spec.Transport.ZeroCopy

/-!
# `up_core::frame`: frame metadata, sizing and route setup

* A frame is described only when its header and payload length satisfy
  `UPProtocol.Transport.Message.bodyValid`: an encoding is present exactly when a payload is. The
  header is kept exactly, and absent and present empty payloads stay apart.
* `PayloadSizing::admits`, and so `record_written` at commit, is
  `UPProtocol.Transport.ZeroCopy.exactSize` of the reserved slot.
* A route's alignment is admitted exactly when it is `UPProtocol.Transport.alignmentOk` and at most
  4096.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

open UpCoreStatusHex.frame

theorem max_frame_len_val : frame.MAX_FRAME_LEN.val = 4294967295 := by simp [frame.MAX_FRAME_LEN]
theorem max_route_align_val : frame.MAX_ROUTE_ALIGN.val = 4096 := by simp [frame.MAX_ROUTE_ALIGN]

/-! ## Describing a frame -/

/-- The specification's message body for an encoding and a payload of `len` bytes. The fields that
`bodyValid` does not read are defaults. -/
def bodyOf (encoding : Option Id16) (len : Option Nat) : Transport.Message where
  id := ⟨0, 0⟩
  kind := .unspecified
  source := ⟨"", 0, 0, 0, 0⟩
  encoding := encoding.map (·.val)
  payload := len.map fun n => List.replicate n 0

theorem bodyValid_iff (e : Option Id16) (len : Option Nat) :
    (bodyOf e len).bodyValid = true ↔ e.isSome = len.isSome := by
  unfold Transport.Message.bodyValid bodyOf
  rcases e with _ | e <;> rcases len with _ | n <;> simp
  have := e.isLt; omega

/-- The outcome of describing a payload of `len` bytes with this encoding: `OutOfRange` above 32
bits, `InvalidArgument` when the body is not valid, otherwise the exact length. -/
def LenOut (e : Option Id16) (len : Option Usize)
    (r : core.result.Result (Option U32) status.UStatusCode) : Prop :=
  if ∃ n ∈ len, 4294967295 < n.val then r = .Err (codeOf .OutOfRange)
  else if (bodyOf e (len.map (·.val))).bodyValid = true then
    ∃ l, r = .Ok l ∧ l.map (·.val) = len.map (·.val)
  else r = .Err (codeOf .InvalidArgument)

theorem checked_len_spec (len : Option Usize) (e : Option Id16) :
    ∃ r, frame.checked_len len e.isSome = ok r ∧ LenOut e len r := by
  unfold frame.checked_len LenOut
  simp only [bodyValid_iff, Option.isSome_map]
  rcases len with _ | n
  · rcases e with _ | e
    · exact ⟨.Ok none, by simp, by simp⟩
    · exact ⟨.Err (codeOf .InvalidArgument), by simp [from_code_eq], by simp⟩
  · by_cases hn : n > frame.MAX_FRAME_LEN
    · have h : 4294967295 < n.val := by have := max_frame_len_val; scalar_tac
      exact ⟨.Err (codeOf .OutOfRange), by simp [hn, from_code_eq], by simp [h]⟩
    · have h : ¬ 4294967295 < n.val := by have := max_frame_len_val; scalar_tac
      rcases e with _ | e
      · exact ⟨.Err (codeOf .InvalidArgument), by simp [hn, from_code_eq], by simp [h]⟩
      · refine ⟨.Ok (some (UScalar.cast .U32 n)), by simp [hn, lift], ?_⟩
        simp only [Option.mem_def, Option.some.injEq, exists_eq_left', h, ↓reduceIte,
          Option.isSome_some, Option.map_some]
        exact ⟨_, rfl, by simp only [Option.map_some, cast_usize_u32 n (by omega)]⟩

/-- The abstract encoding of a borrowed header. -/
theorem view_encoding (h : attributes.header.UAttributesRef) :
    (absView h).encoding = h.encoding.map absU16 := rfl

theorem is_some_eq {α} (o : Option α) : core.option.Option.is_some o = o.isSome := by
  cases o <;> rfl

/-- **`for_len` describes exactly the frames the specification calls valid bodies.** The length and
presence are checked first (`LenOut`). Text that does not fit is then refused with
`ResourceExhausted`. Otherwise the frame lends back the header it was made from. -/
theorem for_len_spec (N M : Usize) (h : attributes.header.UAttributesRef) (len : Option Usize)
    (fmt : WireFormatId) :
    ∃ r lr, frame.FrameMeta.impl.for_len N M h len fmt = ok r ∧
      LenOut (absView h).encoding len lr ∧
      match lr with
      | .Err e => r = .Err e
      | .Ok l => (TokenFits N h ∧ TraceFits M h →
            ∃ m, r = .Ok m ∧ ownedView m.attributes = h ∧ m.payload_len = l ∧ m.format = fmt) ∧
          (¬ (TokenFits N h ∧ TraceFits M h) → r = .Err (codeOf .ResourceExhausted)) := by
  unfold frame.FrameMeta.impl.for_len
  obtain ⟨lr, hl, ho⟩ := checked_len_spec len (h.encoding.map absU16)
  rw [Option.isSome_map] at hl
  simp only [is_some_eq, hl, bind_ok]
  rw [view_encoding]
  cases lr with
  | Err e => exact ⟨_, .Err e, rfl, ho, rfl⟩
  | Ok l =>
    obtain ⟨r, hr, h1, h2, h3⟩ := from_ref_spec N M h
    simp only [hr, bind_ok]
    by_cases ht : TokenFits N h
    · by_cases hc : TraceFits M h
      · obtain ⟨a, rfl, ha, -⟩ := h1 ht hc
        exact ⟨_, .Ok l, rfl, ho, fun _ => ⟨_, rfl, ha, rfl, rfl⟩, fun hn => absurd ⟨ht, hc⟩ hn⟩
      · rw [h3 ht hc]
        exact ⟨_, .Ok l, by simp [from_code_eq], ho, fun hh => absurd hh.2 hc, fun _ => rfl⟩
    · rw [h2 ht]
      exact ⟨_, .Ok l, by simp [from_code_eq], ho, fun hh => absurd hh.1 ht, fun _ => rfl⟩

/-- `from_attributes` makes the same checks on an owned header and keeps that header. -/
theorem from_attributes_spec {N M : Usize} (a : attributes.owned.UAttributes N M)
    (len : Option Usize) (fmt : WireFormatId) :
    ∃ r lr, frame.FrameMeta.impl.from_attributes a len fmt = ok r ∧
      LenOut (absView (ownedView a)).encoding len lr ∧
      match lr with
      | .Err e => r = .Err e
      | .Ok l => r = .Ok ⟨a, l, fmt⟩ := by
  unfold frame.FrameMeta.impl.from_attributes
  obtain ⟨lr, hl, ho⟩ := checked_len_spec len (a.encoding.map absU16)
  rw [Option.isSome_map] at hl
  simp only [attributes.owned.UAttributes.impl.encoding, is_some_eq, hl, bind_ok]
  rw [view_encoding, show (ownedView a).encoding = a.encoding from rfl]
  cases lr with
  | Err e =>
    exact ⟨_, .Err e,
      by simp only [clear_spec, attributes.owned.UAttributes.impl.empty_raw, bind_ok], ho, rfl⟩
  | Ok l => exact ⟨_, .Ok l, rfl, ho, rfl⟩

/-- **A frame is described exactly when its body is valid.** For text that fits and a length of at
most 32 bits, `for_len` succeeds if and only if the specification's `bodyValid` holds, and the frame
then has exactly the given header, length and format. -/
theorem for_len_iff_bodyValid (N M : Usize) (h : attributes.header.UAttributesRef) (len : Option Usize)
    (fmt : WireFormatId) (ht : TokenFits N h) (hc : TraceFits M h) (hl : ∀ n ∈ len, n.val ≤ 4294967295) :
    ((bodyOf (absView h).encoding (len.map (·.val))).bodyValid = true →
      ∃ m, frame.FrameMeta.impl.for_len N M h len fmt = ok (.Ok m) ∧ ownedView m.attributes = h ∧
        m.payload_len.map (·.val) = len.map (·.val) ∧ m.format = fmt) ∧
    ((bodyOf (absView h).encoding (len.map (·.val))).bodyValid = false →
      frame.FrameMeta.impl.for_len N M h len fmt = ok (.Err (codeOf .InvalidArgument))) := by
  obtain ⟨r, lr, hr, ho, hp⟩ := for_len_spec N M h len fmt
  have hno : ¬ ∃ n ∈ len, 4294967295 < n.val := by
    rintro ⟨n, hn, h2⟩; have := hl n hn; omega
  unfold LenOut at ho
  rw [ite_eq_right hno] at ho
  constructor
  · intro hb
    rw [ite_eq_left hb] at ho
    obtain ⟨l, rfl, he⟩ := ho
    obtain ⟨m, rfl, h1, h2, h3⟩ := hp.1 ⟨ht, hc⟩
    exact ⟨m, hr, h1, by rw [h2, he], h3⟩
  · intro hb
    rw [ite_eq_right (by rw [hb]; simp)] at ho
    subst ho; dsimp only at hp; subst hp; exact hr

/-- As `for_len_iff_bodyValid`, for an owned header, which always fits. -/
theorem from_attributes_iff_bodyValid {N M : Usize} (a : attributes.owned.UAttributes N M)
    (len : Option Usize) (fmt : WireFormatId) (hl : ∀ n ∈ len, n.val ≤ 4294967295) :
    ((bodyOf (absView (ownedView a)).encoding (len.map (·.val))).bodyValid = true →
      ∃ m, frame.FrameMeta.impl.from_attributes a len fmt = ok (.Ok m) ∧ m.attributes = a ∧
        m.payload_len.map (·.val) = len.map (·.val) ∧ m.format = fmt) ∧
    ((bodyOf (absView (ownedView a)).encoding (len.map (·.val))).bodyValid = false →
      frame.FrameMeta.impl.from_attributes a len fmt = ok (.Err (codeOf .InvalidArgument))) := by
  obtain ⟨r, lr, hr, ho, hp⟩ := from_attributes_spec a len fmt
  have hno : ¬ ∃ n ∈ len, 4294967295 < n.val := by
    rintro ⟨n, hn, h2⟩; have := hl n hn; omega
  unfold LenOut at ho
  rw [ite_eq_right hno] at ho
  constructor
  · intro hb
    rw [ite_eq_left hb] at ho
    obtain ⟨l, rfl, he⟩ := ho
    dsimp only at hp; subst hp
    exact ⟨_, hr, rfl, he, rfl⟩
  · intro hb
    rw [ite_eq_right (by rw [hb]; simp)] at ho
    subst ho; dsimp only at hp; subst hp; exact hr

/-- The invariant that every constructor establishes and `record_written` keeps: the encoding
tracks the payload. -/
def FrameWf {N M : Usize} (m : FrameMeta N M) : Prop :=
  (bodyOf (absView (ownedView m.attributes)).encoding (m.payload_len.map (·.val))).bodyValid = true

theorem LenOut.wf {e : Option Id16} {len : Option Usize} {l : Option U32} (h : LenOut e len (.Ok l)) :
    (bodyOf e (l.map (·.val))).bodyValid = true := by
  unfold LenOut at h
  split_ifs at h with h1 h2
  · obtain ⟨l', hl, he⟩ := h; cases hl; rw [he]; exact h2

theorem for_len_wf {N M : Usize} {h : attributes.header.UAttributesRef} {len : Option Usize}
    {fmt : WireFormatId} {m : FrameMeta N M} (hm : frame.FrameMeta.impl.for_len N M h len fmt = ok (.Ok m)) :
    FrameWf m := by
  obtain ⟨r, lr, hr, ho, hp⟩ := for_len_spec N M h len fmt
  rw [hm] at hr; simp only [ok.injEq] at hr; subst hr
  cases lr with
  | Err e => cases hp
  | Ok l =>
    by_cases hf : TokenFits N h ∧ TraceFits M h
    · obtain ⟨m', hm', ha, hl, -⟩ := hp.1 hf
      cases hm'; unfold FrameWf; rw [ha, hl]; exact ho.wf
    · have := hp.2 hf; cases this

/-- `describe` is `for_len` at the payload's own length, so what it returns is a valid body. -/
theorem describe_spec (N M : Usize) (h : attributes.header.UAttributesRef) (p : Option (Slice U8))
    (fmt : WireFormatId) :
    frame.FrameMeta.impl.describe N M h p fmt =
      frame.FrameMeta.impl.for_len N M h (p.map Slice.len) fmt ∧
    ∀ m, frame.FrameMeta.impl.describe N M h p fmt = ok (.Ok m) →
      (bodyOf (absView (ownedView m.attributes)).encoding
        (m.payload_len.map (·.val))).bodyValid = true := by
  have he : frame.FrameMeta.impl.describe N M h p fmt =
      frame.FrameMeta.impl.for_len N M h (p.map Slice.len) fmt := by cases p <;> rfl
  exact ⟨he, fun m hm => for_len_wf (he.symm.trans hm)⟩

/-! ## Getters, equality and copies -/

theorem frame_attributes_spec {N M : Usize} (m : FrameMeta N M) :
    frame.FrameMeta.impl.attributes m = ok m.attributes := rfl
theorem frame_payload_len_spec {N M : Usize} (m : FrameMeta N M) :
    frame.FrameMeta.impl.payload_len m = ok m.payload_len := rfl
theorem frame_wire_format_spec {N M : Usize} (m : FrameMeta N M) :
    frame.FrameMeta.impl.wire_format m = ok m.format := rfl

/-- Preflight and the consuming constructor use the very same length decision. -/
theorem check_attributes_len_spec {N M : Usize} (a : attributes.owned.UAttributes N M)
    (len : Option Usize) (fmt : WireFormatId) :
    ∃ lr, frame.checked_len len a.encoding.isSome = ok lr ∧
      LenOut (absView (ownedView a)).encoding len lr ∧
      match lr with
      | .Err e => frame.FrameMeta.impl.check_attributes_len a len = ok (.Err e) ∧
          frame.FrameMeta.impl.from_attributes a len fmt = ok (.Err e)
      | .Ok l => frame.FrameMeta.impl.check_attributes_len a len = ok (.Ok ()) ∧
          frame.FrameMeta.impl.from_attributes a len fmt = ok (.Ok ⟨a,l,fmt⟩) := by
  obtain ⟨lr, hl, ho⟩ := checked_len_spec len (a.encoding.map absU16)
  rw [Option.isSome_map] at hl
  refine ⟨lr, hl, ho, ?_⟩
  cases lr <;> simp only [frame.FrameMeta.impl.check_attributes_len,
    frame.FrameMeta.impl.from_attributes, attributes.owned.UAttributes.impl.encoding,
    is_some_eq, hl, clear_spec, attributes.owned.UAttributes.impl.empty_raw, bind_ok, and_self]

/-- Admission refers to the actual payload presence and the pinned default policy. -/
abbrev SendOK {N M : Usize} (m : FrameMeta N M) : Prop :=
  valid (absView (ownedView m.attributes)) m.payload_len.isSome = true

theorem validate_for_send_spec {N M : Usize} (m : FrameMeta N M) :
    frame.FrameMeta.impl.validate_for_send m =
      ok (if SendOK m then .Ok () else .Err (codeOf .InvalidArgument)) := by
  obtain ⟨r, hr, _, hi⟩ := owned_validate_spec m.attributes m.payload_len.isSome
  unfold frame.FrameMeta.impl.validate_for_send
  simp only [frame_attributes_spec, frame_payload_len_spec, bind_ok, is_some_eq, hr]
  cases r with
  | Ok u => cases u; simp [show SendOK m from hi.mp rfl]
  | Err e =>
    have hn : ¬ SendOK m := by intro h; cases hi.mpr h
    simp [hn, from_code_eq]

theorem validate_for_send_iff {N M : Usize} (m : FrameMeta N M) :
    frame.FrameMeta.impl.validate_for_send m = ok (.Ok ()) ↔ SendOK m := by
  rw [validate_for_send_spec]
  by_cases h : SendOK m <;> simp [h]
  assumption

theorem SendOK.wf {N M : Usize} {m : FrameMeta N M} (h : SendOK m) : FrameWf m := by
  rw [FrameWf, bodyValid_iff, Option.isSome_map]
  unfold SendOK valid at h
  exact beq_iff_eq.mp (Bool.and_eq_true_iff.mp h).2

/-- Only active bytes are observable. Inactive padding has no equality obligation. -/
def SameFrame {N M : Usize} (a b : FrameMeta N M) : Prop :=
  ownedView a.attributes = ownedView b.attributes ∧ a.payload_len = b.payload_len ∧ a.format = b.format

theorem SameFrame.admitted {N M : Usize} {a b : FrameMeta N M} (h : SameFrame a b)
    (hb : SendOK b) : SendOK a := by
  unfold SendOK
  rw [h.1, h.2.1]
  exact hb

theorem active_fits {N : Usize} (t : attributes.text.BoundedText N) :
    (stored t).length ≤ N.val := by
  unfold stored
  split
  · rename_i h
    simp only [Slice.length, Slice.from_val, List.length_take]
    exact le_trans (min_le_left _ _) h
  · simp [Slice.length]

theorem owned_fits {N M : Usize} (a : attributes.owned.UAttributes N M) :
    TokenFits N (ownedView a) ∧ TraceFits M (ownedView a) := by
  constructor
  · intro s hs
    change a.token.map tokenBytes = some s at hs
    obtain ⟨t, _, rfl⟩ := Option.map_eq_some_iff.mp hs
    exact stored_fits t.text
  · intro s hs
    change a.traceparent.map traceBytes = some s at hs
    obtain ⟨t, _, rfl⟩ := Option.map_eq_some_iff.mp hs
    exact stored_fits t.text

/-- Canonical zero-padded copy of a frame header. -/
def canonFrame {N M : Usize} (m : FrameMeta N M) : FrameMeta N M :=
  { m with attributes := canonAttrs m.attributes }

theorem SameFrame_canonFrame {N M : Usize} (m : FrameMeta N M) :
    SameFrame (canonFrame m) m :=
  ⟨ownedView_canonAttrs m.attributes, rfl, rfl⟩

theorem frame_empty_raw_spec (N M : Usize) :
    ∃ m, frame.FrameMeta.impl.empty_raw N M = ok m ∧
      ownedView m.attributes =
        ⟨none, none, none, none, 0#i32, 0#u32, none, none, none, none, none, none⟩ ∧
      m.payload_len = none ∧ m.format = 0#u16 := by
  obtain ⟨a, ha, hv, -⟩ := empty_raw_spec N M
  exact ⟨⟨a, none, 0#u16⟩, by simp [frame.FrameMeta.impl.empty_raw, ha], hv, rfl, rfl⟩

theorem frame_copy_from_raw_ref_spec {N M : Usize} (self : FrameMeta N M)
    (h : attributes.header.UAttributesRef) (len : Option Usize) (fmt : WireFormatId) :
    ∃ r out lr, frame.FrameMeta.impl.copy_from_raw_ref self h len fmt = ok (r, out) ∧
      LenOut (absView h).encoding len lr ∧
      match lr with
      | .Err e => r = .Err e ∧ out = self
      | .Ok l =>
          (TokenFits N h ∧ TraceFits M h →
            r = .Ok () ∧ ownedView out.attributes = h ∧ out.payload_len = l ∧ out.format = fmt) ∧
          (¬ (TokenFits N h ∧ TraceFits M h) →
            r = .Err (codeOf .ResourceExhausted) ∧ out = self) := by
  unfold frame.FrameMeta.impl.copy_from_raw_ref
  obtain ⟨lr, hl, ho⟩ := checked_len_spec len (h.encoding.map absU16)
  rw [Option.isSome_map] at hl
  simp only [is_some_eq, hl, bind_ok]
  rw [view_encoding]
  cases lr with
  | Err e => exact ⟨_, self, .Err e, rfl, ho, rfl, rfl⟩
  | Ok l =>
    obtain ⟨r1, u, hcopy, hok, htok, htr⟩ := copy_from_raw_ref_spec self.attributes h
    simp only [hcopy, bind_ok]
    by_cases ht : TokenFits N h
    · by_cases hc : TraceFits M h
      · obtain ⟨rfl, _, huv, -⟩ := hok ht hc
        exact ⟨.Ok (), ⟨u, l, fmt⟩, .Ok l, rfl, ho,
          fun _ => ⟨rfl, huv, rfl, rfl⟩, fun hn => absurd ⟨ht, hc⟩ hn⟩
      · obtain ⟨rfl, rfl⟩ := htr ht hc
        exact ⟨.Err (codeOf .ResourceExhausted), self, .Ok l, by simp [from_code_eq], ho,
          fun hh => absurd hh.2 hc, fun _ => ⟨rfl, rfl⟩⟩
    · obtain ⟨rfl, rfl⟩ := htok ht
      exact ⟨.Err (codeOf .ResourceExhausted), self, .Ok l, by simp [from_code_eq], ho,
        fun hh => absurd hh.1 ht, fun _ => ⟨rfl, rfl⟩⟩

theorem write_to_spec {N M : Usize} (m out : FrameMeta N M) :
    frame.FrameMeta.impl.write_to m out = ok (canonFrame m) := by
  simp [frame.FrameMeta.impl.write_to, (snapshot_into_spec m.attributes out.attributes).1,
    canonFrame]

theorem write_slot_spec {N M : Usize} (m : FrameMeta N M) (old : Option (FrameMeta N M)) :
    frame.FrameMeta.impl.write_slot m old = ok (some (canonFrame m)) := by
  unfold frame.FrameMeta.impl.write_slot
  cases old with
  | none =>
    obtain ⟨e, he, -⟩ := frame_empty_raw_spec N M
    simp [core.option.Option.is_none, he, write_to_spec]
  | some dst =>
    simp [core.option.Option.is_none, write_to_spec]

theorem frame_clear_spec {N M : Usize} (self : FrameMeta N M) :
    frame.FrameMeta.impl.clear self = frame.FrameMeta.impl.empty_raw N M := by
  unfold frame.FrameMeta.impl.clear frame.FrameMeta.impl.empty_raw
  simp [clear_spec]

theorem wire_format_clone_spec (f : WireFormatId) :
    frame.WireFormatId.Insts.CoreCloneClone.clone f = ok f := rfl

theorem wire_format_eq_spec (a b : WireFormatId) :
    frame.WireFormatId.Insts.CoreCmpPartialEqWireFormatId.eq a b = ok (decide (a = b)) := rfl

theorem wire_format_ne_eq (a b : WireFormatId) :
    core.cmp.PartialEq.ne.trait_default frame.WireFormatId.Insts.CoreCmpPartialEqWireFormatId a b =
      ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default,
    wire_format_eq_spec]
  by_cases h : a = b <;> simp [h]

/-- Frames are equal when their lengths, formats and headers are. -/
theorem frame_eq_spec {N M : Usize} (a b : FrameMeta N M) :
    ∃ r, frame.FrameMeta.Insts.CoreCmpPartialEqFrameMeta.eq a b = ok r ∧
      (r = true ↔ a.payload_len = b.payload_len ∧ a.format = b.format ∧
        RefSame (ownedView a.attributes) (ownedView b.attributes)) := by
  unfold frame.FrameMeta.Insts.CoreCmpPartialEqFrameMeta.eq
  obtain ⟨r, hr, hi, -⟩ := attributes_eq_spec a.attributes b.attributes
  rcases a with ⟨aa, al, af⟩; rcases b with ⟨ba, bl, bf⟩
  simp only at hr hi ⊢
  rcases al with _ | x <;> rcases bl with _ | y <;>
    simp only [bind_ok, wire_format_eq_spec, hr, decide_eq_true_eq, ↓reduceIte, Bool.false_eq_true]
  · by_cases h2 : af = bf <;> simp [h2, hi]
  · exact ⟨false, rfl, by simp⟩
  · exact ⟨false, rfl, by simp⟩
  · by_cases h1 : x = y <;> by_cases h2 : af = bf <;> simp [h1, h2, hi]

/-- `describes`: `payload` has the described presence and length. -/
def Describes {N M : Usize} (m : FrameMeta N M) (p : Option (Slice U8)) : Prop :=
  m.payload_len.map (·.val) = p.map (·.val.length)

theorem describes_spec {N M : Usize} (m : FrameMeta N M) (p : Option (Slice U8)) :
    ∃ r, frame.FrameMeta.impl.describes m p = ok r ∧ (r = true ↔ Describes m p) := by
  unfold frame.FrameMeta.impl.describes Describes
  rcases m.payload_len with _ | l <;> rcases p with _ | b
  · exact ⟨true, rfl, by simp⟩
  · exact ⟨false, rfl, by simp⟩
  · exact ⟨false, rfl, by simp⟩
  · have hl := l.hBounds
    have hb : (Slice.len b).val = b.val.length := Slice.len_val b
    have hc := cast_u32_usize l
    simp only [lift, bind_ok]
    by_cases h : Slice.len b ≤ frame.MAX_FRAME_LEN
    · refine ⟨decide (UScalar.cast .Usize l = Slice.len b), by simp only [h, ↓reduceIte], ?_⟩
      simp only [decide_eq_true_eq, Option.map_some, Option.some.injEq]
      constructor
      · intro he; rw [← hc, he, hb]
      · intro he; apply UScalar.eq_of_val_eq; omega
    · refine ⟨false, by simp only [h, ↓reduceIte], ?_⟩
      have : 4294967295 < b.val.length := by have := max_frame_len_val; scalar_tac
      simp only [Bool.false_eq_true, Option.map_some, Option.some.injEq, false_iff]
      scalar_tac

/-! ## Sizing -/

/-- A sender's slot on route `r`, granted for `reserved` bytes, with `written` recorded. -/
def slotFor (r : Transport.Route) (attrs : Transport.Message) (reserved : Nat)
    (written : Option Nat) : Transport.ZeroCopy.Slot where
  requested := reserved
  extent := r.maxBytes
  length := written
  sample := { message := { attrs with payload := some (List.replicate r.maxBytes 0) } }

/-- **`admits` is the specification's exact-size rule.** For a present payload, on a route whose
largest payload is the reserved length, `admits` holds exactly when `exactSize` accepts the slot
with the written length recorded. A route is `fixed` when the sizing is `Fixed`. -/
theorem admits_spec (s : PayloadSizing) (most len : U32) (r : Transport.Route)
    (attrs : Transport.Message) (hmax : r.maxBytes = most.val)
    (hfix : r.fixed = true ↔ s = .Fixed) :
    frame.PayloadSizing.impl.admits s (some most) (some len) =
      ok (Transport.ZeroCopy.exactSize r (slotFor r attrs most.val (some len.val))) := by
  unfold frame.PayloadSizing.impl.admits Transport.ZeroCopy.exactSize slotFor
  cases s with
  | Bounded =>
    have hf : r.fixed = false := by
      cases h : r.fixed
      · rfl
      · exact absurd (hfix.mp h) (by simp)
    simp [hf, hmax, Transport.Message.bytes]
  | Fixed =>
    have hf : r.fixed = true := hfix.mpr rfl
    simp only [hf, hmax, Transport.Message.bytes]
    by_cases h : len = most
    · subst h; simp
    · have : len.val ≠ most.val := by intro hh; exact h (UScalar.eq_of_val_eq hh)
      simp [h, this]

/-- On a fixed route the request may be strictly smaller than the slot extent.
The pinned exact-size rule bounds the request and compares the commit with it. -/
theorem fixed_request_spec (requested len : U32) (r : Transport.Route)
    (attrs : Transport.Message) (fits : requested.val ≤ r.maxBytes) (fixed : r.fixed = true) :
    frame.PayloadSizing.impl.admits .Fixed (some requested) (some len) =
      ok (Transport.ZeroCopy.exactSize r (slotFor r attrs requested.val (some len.val))) := by
  unfold frame.PayloadSizing.impl.admits Transport.ZeroCopy.exactSize slotFor
  by_cases h : len = requested
  · subst len; simp [fixed, fits, Transport.Message.bytes]
  · have ne : len.val ≠ requested.val := fun he => h (UScalar.eq_of_val_eq he)
    simp [fixed, fits, Transport.Message.bytes, h, ne]

/-- The value of `admits`, presence included. -/
def Admits (s : PayloadSizing) (reserved written : Option U32) : Prop :=
  match reserved, written with
  | none, none => True
  | some most, some len => len.val ≤ most.val ∧ (s = .Fixed → len = most)
  | _, _ => False

theorem admits_total (s : PayloadSizing) (reserved written : Option U32) :
    ∃ b, frame.PayloadSizing.impl.admits s reserved written = ok b ∧
      (b = true ↔ Admits s reserved written) := by
  unfold frame.PayloadSizing.impl.admits Admits
  rcases reserved with _ | most <;> rcases written with _ | len
  · exact ⟨true, rfl, by simp⟩
  · exact ⟨false, rfl, by simp⟩
  · exact ⟨false, rfl, by simp⟩
  · cases s
    · exact ⟨_, rfl, by simp⟩
    · exact ⟨_, rfl, by simp only [decide_eq_true_eq, true_implies]
                        exact ⟨fun h => ⟨by rw [h], h⟩, fun h => h.2⟩⟩

/-- `record_written` stores an admitted length and refuses any other with `InvalidArgument`,
unchanged. `admits_spec` says which lengths are admitted. -/
theorem record_written_spec {N M : Usize} (m : FrameMeta N M) (s : PayloadSizing)
    (written : Option U32) :
    (Admits s m.payload_len written →
      frame.FrameMeta.impl.record_written m s written =
        ok (.Ok (), { m with payload_len := written })) ∧
    (¬ Admits s m.payload_len written →
      frame.FrameMeta.impl.record_written m s written = ok (.Err (codeOf .InvalidArgument), m)) := by
  unfold frame.FrameMeta.impl.record_written
  obtain ⟨b, hb, hi⟩ := admits_total s m.payload_len written
  rw [hb, bind_ok]
  constructor
  · intro h; rw [hi.mpr h]; rfl
  · intro h
    have : b = false := by cases b; rfl; exact absurd (hi.mp rfl) h
    subst this; simp [from_code_eq]

/-- A recorded length keeps the encoding tracking the payload. -/
theorem record_written_wf {N M : Usize} {m m' : FrameMeta N M} {s : PayloadSizing}
    {written : Option U32} {x : Unit} (hw : FrameWf m)
    (h : frame.FrameMeta.impl.record_written m s written = ok (.Ok x, m')) :
    (bodyOf (absView (ownedView m'.attributes)).encoding
      (m'.payload_len.map (·.val))).bodyValid = true := by
  obtain ⟨h1, h2⟩ := record_written_spec m s written
  by_cases ha : Admits s m.payload_len written
  · rw [h1 ha] at h; simp only [ok.injEq, Prod.mk.injEq] at h; obtain ⟨-, rfl⟩ := h
    unfold FrameWf at hw
    rw [bodyValid_iff] at hw ⊢
    rw [hw]
    unfold Admits at ha
    revert ha; rcases m.payload_len with _ | a <;> rcases written with _ | b <;> simp
  · rw [h2 ha] at h; simp at h

/-- `record_written` always returns, and the described body stays valid whether or not the length is
admitted. -/
theorem record_written_refines {N M : Usize} (m : FrameMeta N M) (s : PayloadSizing)
    (written : Option U32) (hw : FrameWf m) :
    ∃ r m', frame.FrameMeta.impl.record_written m s written = ok (r, m') ∧
      (r = .Ok () ↔ Admits s m.payload_len written) ∧ (r ≠ .Ok () → m' = m) ∧
      (bodyOf (absView (ownedView m'.attributes)).encoding
        (m'.payload_len.map (·.val))).bodyValid = true := by
  obtain ⟨h1, h2⟩ := record_written_spec m s written
  by_cases ha : Admits s m.payload_len written
  · exact ⟨_, _, h1 ha, by simp [ha], fun h => absurd rfl h, record_written_wf hw (h1 ha)⟩
  · exact ⟨_, _, h2 ha, by simp [ha], fun _ => rfl, hw⟩

/-! ## Directions and route setup -/

/-- What a direction allows, as (send, receive). -/
def directionAllows : RouteDirection → Bool × Bool
  | .SendOnly => (true, false)
  | .ReceiveOnly => (false, true)
  | .Bidirectional => (true, true)

theorem allows_send_spec (d : RouteDirection) :
    frame.RouteDirection.impl.allows_send d = ok (directionAllows d).1 := by cases d <;> rfl
theorem allows_receive_spec (d : RouteDirection) :
    frame.RouteDirection.impl.allows_receive d = ok (directionAllows d).2 := by cases d <;> rfl

theorem is_route_align_spec (a : U32) :
    frame.is_route_align a = ok (Transport.alignmentOk a.val && decide (a.val ≤ 4096)) := by
  unfold frame.is_route_align Transport.alignmentOk
  have hm := max_route_align_val
  by_cases h0 : a = 0#u32
  · subst h0; simp
  · have h0' : a.val ≠ 0 := by intro h; exact h0 (UScalar.eq_of_val_eq h)
    by_cases h1 : a > frame.MAX_ROUTE_ALIGN
    · have : ¬ a.val ≤ 4096 := by scalar_tac
      simp [h0, h1, this]
    · have h1' : a.val ≤ 4096 := by scalar_tac
      have hs : (core.num.U32.wrapping_sub a 1#u32).val = a.val - 1 := by
        rw [core.num.U32.wrapping_sub_val_eq]
        have hs : UScalar.size UScalarTy.U32 = 4294967296 := by
          simp [UScalarTy.U32_numBits_eq, U32.size, U32.numBits_def]
        simp only [hs, show (1#u32).val = 1 from rfl]; omega
      simp only [h0, h1, ↓reduceIte, lift, bind_ok]
      have ha : (a &&& core.num.U32.wrapping_sub a 1#u32).val = a.val &&& (a.val - 1) := by
        rw [UScalar.val_and, hs]
      by_cases h2 : a.val &&& (a.val - 1) = 0
      · have : a &&& core.num.U32.wrapping_sub a 1#u32 = 0#u32 :=
          UScalar.eq_of_val_eq (by rw [ha, h2]; rfl)
        simp [this, h2, h0', h1']
      · have : a &&& core.num.U32.wrapping_sub a 1#u32 ≠ 0#u32 := by
          intro h; apply h2; rw [← ha, h]; rfl
        simp [this, h2]

/-- `RouteSetup::new` admits exactly the alignments that the specification calls valid, up to one
page. The other settings are the documented defaults. -/
theorem setup_new_spec (p : AdmissionPath) (d : RouteDirection) (a len : U32) :
    frame.RouteSetup.impl.new p d a len =
      ok (if Transport.alignmentOk a.val && decide (a.val ≤ 4096) then
            .Ok ⟨p, d, a, len, none, .Bounded⟩
          else .Err (codeOf .InvalidArgument)) := by
  unfold frame.RouteSetup.impl.new
  rw [is_route_align_spec, bind_ok]
  cases (Transport.alignmentOk a.val && decide (a.val ≤ 4096)) <;> simp [from_code_eq]

theorem with_max_metadata_len_spec (s : RouteSetup) (len : U32) :
    frame.RouteSetup.impl.with_max_metadata_len s len = ok { s with max_metadata_len := some len } := rfl
theorem with_sizing_spec (s : RouteSetup) (z : PayloadSizing) :
    frame.RouteSetup.impl.with_sizing s z = ok { s with sizing := z } := rfl
theorem setup_path_spec (s : RouteSetup) : frame.RouteSetup.impl.path s = ok s.path := rfl
theorem setup_direction_spec (s : RouteSetup) : frame.RouteSetup.impl.direction s = ok s.direction := rfl
theorem setup_align_spec (s : RouteSetup) : frame.RouteSetup.impl.align s = ok s.align := rfl
theorem setup_max_payload_len_spec (s : RouteSetup) :
    frame.RouteSetup.impl.max_payload_len s = ok s.max_payload_len := rfl
theorem setup_max_metadata_len_spec (s : RouteSetup) :
    frame.RouteSetup.impl.max_metadata_len s = ok s.max_metadata_len := rfl
theorem setup_sizing_spec (s : RouteSetup) : frame.RouteSetup.impl.sizing s = ok s.sizing := rfl

theorem setup_clone_spec (s : RouteSetup) : frame.RouteSetup.Insts.CoreCloneClone.clone s = ok s := rfl
theorem path_clone_spec (p : AdmissionPath) :
    frame.AdmissionPath.Insts.CoreCloneClone.clone p = ok p := rfl
theorem direction_clone_spec (d : RouteDirection) :
    frame.RouteDirection.Insts.CoreCloneClone.clone d = ok d := rfl
theorem sizing_clone_spec (z : PayloadSizing) :
    frame.PayloadSizing.Insts.CoreCloneClone.clone z = ok z := rfl

/-! ## Handles, origins and marks -/

theorem handle_new_spec (o : TransportOrigin) (i g : U32) :
    frame.RouteHandle.impl.new o i g = ok ⟨o, i, g⟩ := rfl
theorem handle_origin_spec (h : RouteHandle) : frame.RouteHandle.impl.origin h = ok h.origin := rfl
theorem handle_index_spec (h : RouteHandle) : frame.RouteHandle.impl.index h = ok h.index := rfl
theorem handle_generation_spec (h : RouteHandle) :
    frame.RouteHandle.impl.generation h = ok h.generation := rfl
theorem handle_clone_spec (h : RouteHandle) :
    frame.RouteHandle.Insts.CoreCloneClone.clone h = ok h := rfl
theorem origin_clone_spec (o : TransportOrigin) :
    frame.TransportOrigin.Insts.CoreCloneClone.clone o = ok o := rfl
theorem mark_clone_spec (m : DrainMark) : frame.DrainMark.Insts.CoreCloneClone.clone m = ok m := rfl

end UpCoreTransport
