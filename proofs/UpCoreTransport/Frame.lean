-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Lease
import UpCoreAttributes.Header
import UpCoreTime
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
  · by_cases h : 4294967295 < n.val
    · exact ⟨.Err (codeOf .OutOfRange),
        by simp [usize_to_u32_of_gt n h, from_code_eq], by simp [h]⟩
    · have hle : n.val ≤ 4294967295 := by omega
      rcases e with _ | e
      · exact ⟨.Err (codeOf .InvalidArgument),
          by simp [usize_to_u32_of_le n hle, from_code_eq], by simp [h]⟩
      · refine ⟨.Ok (some (UScalar.cast .U32 n)),
          by simp [usize_to_u32_of_le n hle], ?_⟩
        simp only [Option.mem_def, Option.some.injEq, exists_eq_left', h, ↓reduceIte,
          Option.isSome_some, Option.map_some]
        exact ⟨_, rfl, by simp only [Option.map_some, cast_usize_u32 n hle]⟩

/-- Borrowed view of an owned frame header. -/
def frameMetaRefView {N M : Usize} (m : frame.FrameMeta N M) : frame.FrameMetaRef :=
  { attributes := ownedView m.attributes, payload_len := m.payload_len, format := m.format }

theorem as_frame_ref_eq {N M : Usize} (m : frame.FrameMeta N M) :
    frame.FrameMeta.impl.as_frame_ref m = ok (frameMetaRefView m) := by
  unfold frame.FrameMeta.impl.as_frame_ref frameMetaRefView
  rw [as_attributes_ref_eq, bind_ok]

theorem frame_ref_payload_len_spec (m : frame.FrameMetaRef) :
    frame.FrameMetaRef.impl.payload_len m = ok m.payload_len := rfl

theorem frame_ref_wire_format_spec (m : frame.FrameMetaRef) :
    frame.FrameMetaRef.impl.wire_format m = ok m.format := rfl

theorem frame_ref_attributes_spec (m : frame.FrameMetaRef) :
    frame.FrameMetaRef.impl.attributes m = ok m.attributes := rfl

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
    exact ⟨_, .Err e, by simp only [clear_spec, bind_ok], ho, rfl⟩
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
    is_some_eq, hl, clear_spec, bind_ok, and_self]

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
    change tokenSlotBytes a.token = some s at hs
    unfold tokenSlotBytes at hs
    cases hp : a.token.present with
    | false => simp [hp] at hs
    | true =>
      simp only [hp, ↓reduceIte, Option.some.injEq] at hs
      subst hs
      exact stored_fits a.token.text
  · intro s hs
    change a.traceparent.map traceBytes = some s at hs
    obtain ⟨t, _, rfl⟩ := Option.map_eq_some_iff.mp hs
    exact stored_fits t.text

theorem frame_empty_raw_spec (N M : Usize) :
    ∃ m, frame.FrameMeta.impl.empty_raw N M = ok m ∧
      ownedView m.attributes =
        ⟨none, none, none, none, 0#i32, 0#u32, none, none, none, none, none, none⟩ ∧
      m.payload_len = none ∧ m.format = 0#u16 := by
  obtain ⟨a, ha, hv, -⟩ := empty_raw_spec N M
  exact ⟨⟨a, none, 0#u16⟩, by simp [frame.FrameMeta.impl.empty_raw, ha], hv, rfl, rfl⟩

theorem frame_empty_const_spec (N M : Usize) :
    frame.FrameMeta.impl.EMPTY N M = frame.FrameMeta.impl.empty_raw N M := by
  simp [frame.FrameMeta.impl.EMPTY]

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

/-- Result of clearing a frame metadata slot in place. -/
def clearedFrame {N M : Usize} (self : FrameMeta N M) : FrameMeta N M :=
  ⟨clearedAttrs self.attributes, none, 0#u16⟩

theorem frame_clear_spec {N M : Usize} (self : FrameMeta N M) :
    frame.FrameMeta.impl.clear self = ok (clearedFrame self) := by
  unfold frame.FrameMeta.impl.clear clearedFrame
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
  unfold frame.FrameMeta.impl.describes frame.len_describes Describes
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

theorem frame_meta_ref_clone_spec (m : frame.FrameMetaRef) :
    frame.FrameMetaRef.Insts.CoreCloneClone.clone m = ok m := by
  unfold frame.FrameMetaRef.Insts.CoreCloneClone.clone
  obtain ⟨ur, hur, rfl, _⟩ := attributes_ref_clone_spec m.attributes
  rw [hur, bind_ok]

theorem tx_route_clone_spec (r : frame.TxRoute) :
    frame.TxRoute.Insts.CoreCloneClone.clone r = ok r := rfl

theorem rx_route_clone_spec (r : frame.RxRoute) :
    frame.RxRoute.Insts.CoreCloneClone.clone r = ok r := rfl

theorem bidi_route_clone_spec (r : frame.BidiRoute) :
    frame.BidiRoute.Insts.CoreCloneClone.clone r = ok r := rfl

/-! ## Borrowed frame views (`FrameMetaRef`), sizing constants, widening, and validated init -/

theorem frame_ref_for_len_spec (h : attributes.header.UAttributesRef) (len : Option Usize)
    (fmt : WireFormatId) :
    ∃ r lr, frame.FrameMetaRef.impl.for_len h len fmt = ok r ∧
      LenOut (absView h).encoding len lr ∧
      match lr with
      | .Err e => r = .Err e
      | .Ok l => r = .Ok { attributes := h, payload_len := l, format := fmt } := by
  unfold frame.FrameMetaRef.impl.for_len
  obtain ⟨lr, hl, ho⟩ := checked_len_spec len (h.encoding.map absU16)
  rw [Option.isSome_map] at hl
  simp only [is_some_eq, hl, bind_ok]
  rw [view_encoding]
  cases lr with
  | Err e => exact ⟨_, .Err e, rfl, ho, rfl⟩
  | Ok l =>
    obtain ⟨h', hh', rfl, -⟩ := attributes_ref_clone_spec h
    exact ⟨_, .Ok l, by simp only [hh', bind_ok], ho, rfl⟩

theorem frame_ref_describe_spec (h : attributes.header.UAttributesRef)
    (p : Option (Slice U8)) (fmt : WireFormatId) :
    ∃ r lr, frame.FrameMetaRef.impl.describe h p fmt = ok r ∧
      LenOut (absView h).encoding (p.map Slice.len) lr ∧
      match lr with
      | .Err e => r = .Err e
      | .Ok l => r = .Ok { attributes := h, payload_len := l, format := fmt } := by
  unfold frame.FrameMetaRef.impl.describe
  cases p with
  | none => exact frame_ref_for_len_spec h none fmt
  | some b => exact frame_ref_for_len_spec h (some (Slice.len b)) fmt

def DescribesRef (m : FrameMetaRef) (p : Option (Slice U8)) : Prop :=
  m.payload_len.map (·.val) = p.map (·.val.length)

theorem frame_ref_describes_spec (m : FrameMetaRef) (p : Option (Slice U8)) :
    ∃ r, frame.FrameMetaRef.impl.describes m p = ok r ∧ (r = true ↔ DescribesRef m p) := by
  unfold frame.FrameMetaRef.impl.describes frame.len_describes DescribesRef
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

/-- Whether a borrowed frame view is valid for sending under the pinned specification. -/
abbrev SendOKRef (m : FrameMetaRef) : Prop :=
  valid (absView m.attributes) m.payload_len.isSome = true

theorem frame_ref_validate_for_send_spec (m : FrameMetaRef) :
    frame.FrameMetaRef.impl.validate_for_send m =
      ok (if SendOKRef m then .Ok () else .Err (codeOf .InvalidArgument)) := by
  obtain ⟨r, hr, _, hi⟩ := validate_spec m.attributes m.payload_len.isSome
  unfold frame.FrameMetaRef.impl.validate_for_send
  simp only [is_some_eq, hr, bind_ok]
  cases r with
  | Ok u => cases u; simp [show SendOKRef m from hi.mp rfl]
  | Err e =>
    have hn : ¬ SendOKRef m := by intro h; cases hi.mpr h
    simp [hn, from_code_eq]

theorem frame_ref_eq_spec (a b : FrameMetaRef) :
    ∃ r, frame.FrameMetaRef.Insts.CoreCmpPartialEqFrameMetaRef.eq a b = ok r ∧
      (r = true ↔ a.payload_len = b.payload_len ∧ a.format = b.format ∧
        RefSame a.attributes b.attributes) := by
  unfold frame.FrameMetaRef.Insts.CoreCmpPartialEqFrameMetaRef.eq
  obtain ⟨b1, h1, i1⟩ := same_u32_spec a.payload_len b.payload_len
  obtain ⟨b2, h2, i2⟩ := ref_eq_same a.attributes b.attributes
  simp only [h1, wire_format_eq_spec, bind_ok]
  exact chain_step i1 (chain_step (decide_eq_true_iff) ⟨b2, h2, i2⟩)

theorem frame_ref_ne_spec (a b : FrameMetaRef) :
    ∃ r, core.cmp.PartialEq.ne.trait_default
      frame.FrameMetaRef.Insts.CoreCmpPartialEqFrameMetaRef a b = ok r ∧
      (r = true ↔ ¬ (a.payload_len = b.payload_len ∧ a.format = b.format ∧
        RefSame a.attributes b.attributes)) := by
  obtain ⟨e, he, hi⟩ := frame_ref_eq_spec a b
  refine ⟨!e, ?_, by rw [Bool.not_eq_true', Bool.eq_false_iff]; exact not_congr hi⟩
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default, he]
  cases e <;> simp

theorem frame_ref_from_meta_spec {N M : Usize} (m : FrameMeta N M) :
    frame.FrameMetaRef.Insts.CoreConvertFromSharedAFrameMeta.from m = ok (frameMetaRefView m) ∧
      (frame.FrameMetaRef.Insts.CoreConvertFromSharedAFrameMeta N M).1 m =
        ok (frameMetaRefView m) := by
  exact ⟨as_frame_ref_eq m, as_frame_ref_eq m⟩

theorem frame_max_meta_bytes_spec (N M : Usize) :
    frame.FrameMeta.impl.MAX_FRAME_META_BYTES N M = profiles.max_frame_meta_bytes N M := by
  simp [frame.FrameMeta.impl.MAX_FRAME_META_BYTES]

theorem frame_stack_safe_by_value_spec (N M : Usize) :
    frame.FrameMeta.impl.STACK_SAFE_BY_VALUE N M =
      (do let n ← profiles.max_frame_meta_bytes N M
          ok (n <= profiles.STACK_VALUE_LIMIT)) := by
  simp [frame.FrameMeta.impl.STACK_SAFE_BY_VALUE, frame.FrameMeta.impl.MAX_FRAME_META_BYTES]

/-- `FrameMeta::init_validated` checks body length/encoding consistency, validates the header
against the pinned spec, and preflights text capacities before overwriting `self`. -/
theorem frame_init_validated_spec {N M : Usize} (self : FrameMeta N M)
    (h : attributes.header.UAttributesRef) (len : Option Usize) (fmt : WireFormatId) :
    ∃ r out lr, frame.FrameMeta.impl.init_validated self h len fmt = ok (r, out) ∧
      LenOut (absView h).encoding len lr ∧
      match lr with
      | .Err e => r = .Err e ∧ out = self
      | .Ok l =>
        (valid (absView h) l.isSome = false → r = .Err (codeOf .InvalidArgument) ∧ out = self) ∧
        (valid (absView h) l.isSome = true →
          (TokenFits N h ∧ TraceFits M h →
            r = .Ok () ∧ ownedView out.attributes = h ∧ out.payload_len = l ∧ out.format = fmt) ∧
          (¬ (TokenFits N h ∧ TraceFits M h) →
            r = .Err (codeOf .ResourceExhausted) ∧ out = self)) := by
  unfold frame.FrameMeta.impl.init_validated
  obtain ⟨lr, hl, ho⟩ := checked_len_spec len (h.encoding.map absU16)
  rw [Option.isSome_map] at hl
  simp only [is_some_eq, hl, bind_ok]
  rw [view_encoding]
  cases lr with
  | Err e => exact ⟨.Err e, self, .Err e, rfl, ho, ⟨rfl, rfl⟩⟩
  | Ok l =>
    obtain ⟨vr, hvr, _, hvi⟩ := validate_spec h l.isSome
    simp only [hvr, bind_ok]
    cases vr with
    | Err _ =>
      have hbad : valid (absView h) l.isSome = false := by
        cases hv : valid (absView h) l.isSome
        · rfl
        · cases hvi.mpr hv
      exact ⟨.Err (codeOf .InvalidArgument), self, .Ok l, by simp [from_code_eq], ho,
        ⟨fun _ => ⟨rfl, rfl⟩, fun hv => by rw [hbad] at hv; cases hv⟩⟩
    | Ok u =>
      cases u
      have hgood : valid (absView h) l.isSome = true := hvi.mp rfl
      obtain ⟨cr, aout, hcr, hok, htok, htr⟩ := copy_from_raw_ref_spec self.attributes h
      simp only [hcr, bind_ok]
      by_cases ht : TokenFits N h
      · by_cases hp : TraceFits M h
        · obtain ⟨hr, hout, hview, -⟩ := hok ht hp
          subst hr; subst hout
          exact ⟨.Ok (), ⟨canonFromView self.attributes h ht hp, l, fmt⟩, .Ok l, rfl, ho,
            ⟨fun hf => (by rw [hgood] at hf; cases hf),
             fun _ => ⟨fun _ => ⟨rfl, hview, rfl, rfl⟩, fun hn => absurd ⟨ht, hp⟩ hn⟩⟩⟩
        · obtain ⟨hr, hout⟩ := htr ht hp
          subst hr; rw [hout]
          rcases self with ⟨sa, sl, sf⟩
          exact ⟨.Err (codeOf .ResourceExhausted), ⟨sa, sl, sf⟩, .Ok l, by simp [from_code_eq], ho,
            ⟨fun hf => (by rw [hgood] at hf; cases hf),
             fun _ => ⟨fun hth => absurd hth.2 hp, fun _ => ⟨rfl, rfl⟩⟩⟩⟩
      · obtain ⟨hr, hout⟩ := htok ht
        subst hr; rw [hout]
        rcases self with ⟨sa, sl, sf⟩
        exact ⟨.Err (codeOf .ResourceExhausted), ⟨sa, sl, sf⟩, .Ok l, by simp [from_code_eq], ho,
          ⟨fun hf => (by rw [hgood] at hf; cases hf),
           fun _ => ⟨fun hth => absurd hth.1 ht, fun _ => ⟨rfl, rfl⟩⟩⟩⟩

theorem frame_copy_from_meta_ref_spec {N M : Usize} (self : FrameMeta N M) (src : FrameMetaRef) :
    ∃ r out, frame.FrameMeta.impl.copy_from_meta_ref self src = ok (r, out) ∧
      (∀ (ht : TokenFits N src.attributes) (hp : TraceFits M src.attributes),
        r = .Ok () ∧ out = ⟨canonFromView self.attributes src.attributes ht hp,
          src.payload_len, src.format⟩ ∧ frameMetaRefView out = src) ∧
      (¬ TokenFits N src.attributes →
        ∃ cap, attributes.owned.cap_u32 N = ok cap ∧
          r = .Err { field := .Token, capacity := cap } ∧ out = self) ∧
      (TokenFits N src.attributes → ¬ TraceFits M src.attributes →
        ∃ cap, attributes.owned.cap_u32 M = ok cap ∧
          r = .Err { field := .TraceParent, capacity := cap } ∧ out = self) := by
  unfold frame.FrameMeta.impl.copy_from_meta_ref
  obtain ⟨r0, aout, hcp, hok, htok, htr⟩ := copy_from_ref_budget_spec self.attributes src.attributes
  simp only [hcp, bind_ok]
  by_cases ht : TokenFits N src.attributes
  · by_cases hp : TraceFits M src.attributes
    · obtain ⟨hr, hout, hview⟩ := hok ht hp
      subst hr; subst hout
      refine ⟨.Ok (), _, rfl, ?_, fun h => absurd ht h, fun _ h => absurd hp h⟩
      intro _ _
      refine ⟨rfl, rfl, ?_⟩
      rcases src with ⟨sa, sl, sf⟩
      simp only [frameMetaRefView] at hview ⊢
      simp [hview]
    · obtain ⟨cap, hcap, hr, hout⟩ := htr ht hp
      subst hr; rw [hout]
      rcases self with ⟨sa, sl, sf⟩
      exact ⟨.Err { field := .TraceParent, capacity := cap }, ⟨sa, sl, sf⟩, rfl,
        fun _ h => absurd h hp, fun h => absurd ht h, fun _ _ => ⟨cap, hcap, rfl, rfl⟩⟩
  · obtain ⟨cap, hcap, hr, hout⟩ := htok ht
    subst hr; rw [hout]
    rcases self with ⟨sa, sl, sf⟩
    exact ⟨.Err { field := .Token, capacity := cap }, ⟨sa, sl, sf⟩, rfl,
      fun h _ => absurd h ht, fun _ => ⟨cap, hcap, rfl, rfl⟩, fun h _ => absurd h ht⟩

theorem frame_copy_from_profile_spec {N M ST SR : Usize}
    (self : FrameMeta N M) (src : FrameMeta ST SR) :
    ∃ r out, frame.FrameMeta.impl.copy_from_profile self src = ok (r, out) ∧
      (TokenFits N (ownedView src.attributes) → TraceFits M (ownedView src.attributes) →
        r = .Ok () ∧ frameMetaRefView out = frameMetaRefView src) ∧
      (¬ TokenFits N (ownedView src.attributes) →
        ∃ cap, attributes.owned.cap_u32 N = ok cap ∧
          r = .Err { field := .Token, capacity := cap } ∧ out = self) ∧
      (TokenFits N (ownedView src.attributes) → ¬ TraceFits M (ownedView src.attributes) →
        ∃ cap, attributes.owned.cap_u32 M = ok cap ∧
          r = .Err { field := .TraceParent, capacity := cap } ∧ out = self) := by
  unfold frame.FrameMeta.impl.copy_from_profile
  rw [as_frame_ref_eq, bind_ok]
  obtain ⟨r, out, hcp, hok, htok, htr⟩ := frame_copy_from_meta_ref_spec self (frameMetaRefView src)
  exact ⟨r, out, hcp, fun ht hp => let ⟨h1, _, h3⟩ := hok ht hp; ⟨h1, h3⟩, htok, htr⟩

theorem frame_widen_from_spec {N M ST SR : Usize}
    (inst : profiles.WidensTo (profiles.Custom ST SR) (profiles.Custom N M))
    (self : FrameMeta N M) (src : FrameMeta ST SR)
    (ht : ST.val ≤ N.val) (hr : SR.val ≤ M.val) :
    ∃ out, frame.FrameMeta.impl.widen_from inst self src = ok out ∧
      frameMetaRefView out = frameMetaRefView src := by
  unfold frame.FrameMeta.impl.widen_from
  obtain ⟨r, out, hcp, hok, -⟩ := frame_copy_from_profile_spec self src
  obtain ⟨rfl, hview⟩ := hok (owned_token_fits_of_le src.attributes ht)
    (owned_trace_fits_of_le src.attributes hr)
  exact ⟨out, by simp [hcp], hview⟩

theorem frame_write_slot_ref_spec {N M : Usize} (src : FrameMetaRef)
    (dst : FrameMeta N M) (present : Bool)
    (ht : TokenFits N src.attributes) (hp : TraceFits M src.attributes) :
    frame.FrameMeta.impl.write_slot_ref src dst present =
      ok (⟨canonFromView dst.attributes src.attributes ht hp,
            src.payload_len, src.format⟩, true) := by
  unfold frame.FrameMeta.impl.write_slot_ref
  obtain ⟨r, out, hcp, hok, -⟩ := frame_copy_from_meta_ref_spec dst src
  obtain ⟨rfl, rfl, -⟩ := hok ht hp
  simp [hcp]

/-! ## Split `TxRoute`, `RxRoute`, and `BidiRoute` tokens -/

theorem tx_route_new_spec (h : RouteHandle) : frame.TxRoute.impl.new h = ok h := rfl
theorem tx_route_handle_spec (r : TxRoute) : frame.TxRoute.impl.handle r = ok r := rfl
theorem tx_route_from_setup_spec (h : RouteHandle) (s : RouteSetup) :
    frame.TxRoute.impl.from_setup h s =
      ok (if (directionAllows s.direction).1 then .Ok h
          else .Err (codeOf .FailedPrecondition)) := by
  unfold frame.TxRoute.impl.from_setup
  simp only [setup_direction_spec, allows_send_spec, bind_ok]
  cases (directionAllows s.direction).1 <;> simp [from_code_eq]

theorem tx_route_eq_spec (a b : TxRoute) :
    frame.TxRoute.Insts.CoreCmpPartialEqTxRoute.eq a b = ok (decide (a = b)) :=
  route_handle_eq_eq a b

theorem tx_route_ne_spec (a b : TxRoute) :
    core.cmp.PartialEq.ne.trait_default frame.TxRoute.Insts.CoreCmpPartialEqTxRoute a b =
      ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default, tx_route_eq_spec]
  by_cases h : a = b <;> simp [h]

theorem rx_route_new_spec (h : RouteHandle) : frame.RxRoute.impl.new h = ok h := rfl
theorem rx_route_handle_spec (r : RxRoute) : frame.RxRoute.impl.handle r = ok r := rfl
theorem rx_route_from_setup_spec (h : RouteHandle) (s : RouteSetup) :
    frame.RxRoute.impl.from_setup h s =
      ok (if (directionAllows s.direction).2 then .Ok h
          else .Err (codeOf .FailedPrecondition)) := by
  unfold frame.RxRoute.impl.from_setup
  simp only [setup_direction_spec, allows_receive_spec, bind_ok]
  cases (directionAllows s.direction).2 <;> simp [from_code_eq]

theorem rx_route_eq_spec (a b : RxRoute) :
    frame.RxRoute.Insts.CoreCmpPartialEqRxRoute.eq a b = ok (decide (a = b)) :=
  route_handle_eq_eq a b

theorem rx_route_ne_spec (a b : RxRoute) :
    core.cmp.PartialEq.ne.trait_default frame.RxRoute.Insts.CoreCmpPartialEqRxRoute a b =
      ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default, rx_route_eq_spec]
  by_cases h : a = b <;> simp [h]

theorem bidi_route_new_spec (h : RouteHandle) : frame.BidiRoute.impl.new h = ok h := rfl
theorem bidi_route_handle_spec (r : BidiRoute) : frame.BidiRoute.impl.handle r = ok r := rfl
theorem bidi_route_tx_spec (r : BidiRoute) : frame.BidiRoute.impl.tx r = ok r := rfl
theorem bidi_route_rx_spec (r : BidiRoute) : frame.BidiRoute.impl.rx r = ok r := rfl
theorem bidi_route_split_spec (r : BidiRoute) : frame.BidiRoute.impl.split r = ok (r, r) := rfl
theorem bidi_route_from_setup_spec (h : RouteHandle) (s : RouteSetup) :
    frame.BidiRoute.impl.from_setup h s =
      ok (if (directionAllows s.direction).1 && (directionAllows s.direction).2 then .Ok h
          else .Err (codeOf .FailedPrecondition)) := by
  unfold frame.BidiRoute.impl.from_setup
  simp only [setup_direction_spec, allows_send_spec, allows_receive_spec, bind_ok]
  cases (directionAllows s.direction).1 <;> cases (directionAllows s.direction).2 <;>
    simp [from_code_eq]

theorem bidi_route_eq_spec (a b : BidiRoute) :
    frame.BidiRoute.Insts.CoreCmpPartialEqBidiRoute.eq a b = ok (decide (a = b)) :=
  route_handle_eq_eq a b

theorem bidi_route_ne_spec (a b : BidiRoute) :
    core.cmp.PartialEq.ne.trait_default frame.BidiRoute.Insts.CoreCmpPartialEqBidiRoute a b =
      ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default, bidi_route_eq_spec]
  by_cases h : a = b <;> simp [h]

/-! ## `UMessage::to_frame_meta_ref`, `RouteSpec`, `RxHeader`, and `FrameMeta::decode_attributes_into` -/

theorem umessage_to_frame_meta_ref_spec (m : attributes.header.UMessage) (fmt : WireFormatId) :
    ∃ r, attributes.header.UMessage.impl.to_frame_meta_ref m fmt = ok r ∧
      match m.attributes with
      | none => r = .Err (codeOf .InvalidArgument)
      | some h => ∃ lr, LenOut (absView h).encoding (m.payload.map Slice.len) lr ∧
          match lr with
          | .Err e => r = .Err e
          | .Ok l => r = .Ok { attributes := h, payload_len := l, format := fmt } := by
  unfold attributes.header.UMessage.impl.to_frame_meta_ref
  cases hm : m.attributes with
  | none =>
    exact ⟨.Err (codeOf .InvalidArgument),
      by simp [status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq], rfl⟩
  | some h =>
    obtain ⟨r, lr, hr, ho, hp⟩ := frame_ref_describe_spec h m.payload fmt
    exact ⟨r, hr, lr, ho, hp⟩

theorem route_spec_clone_spec (s : RouteSpec) :
    frame.RouteSpec.Insts.CoreCloneClone.clone s = ok s := rfl

theorem route_spec_new_spec (src : uri.UUri) (dst : Option uri.UUri) (fmt : WireFormatId) :
    frame.RouteSpec.impl.new src dst fmt = ok ⟨src, dst, fmt⟩ := rfl

theorem route_spec_as_frame_meta_ref_spec (s : RouteSpec) :
    ∃ r, frame.RouteSpec.impl.as_frame_meta_ref s = ok r ∧
      r.attributes.source = some s.source ∧ r.attributes.sink = s.sink ∧
      r.payload_len = none ∧ r.format = s.format := by
  unfold frame.RouteSpec.impl.as_frame_meta_ref
  simp only [empty_eq, bind_ok]
  exact ⟨_, rfl, rfl, rfl, rfl, rfl⟩

/-- Bitmask encoding presence flags in `RxHeader`. -/
def rxFlags (bId bPerm bReq bCs bEnc bLen : Bool) : U8 :=
  (if bId then frame.RX_FLAG_ID else 0#u8) |||
  (if bPerm then frame.RX_FLAG_PERMISSION else 0#u8) |||
  (if bReq then frame.RX_FLAG_REQUEST_ID else 0#u8) |||
  (if bCs then frame.RX_FLAG_COMMSTATUS else 0#u8) |||
  (if bEnc then frame.RX_FLAG_ENCODING else 0#u8) |||
  (if bLen then frame.RX_FLAG_PAYLOAD else 0#u8)

private theorem rxFlags_bits (b0 b1 b2 b3 b4 b5 : Bool) :
    ((rxFlags b0 b1 b2 b3 b4 b5 &&& frame.RX_FLAG_ID) != 0#u8) = b0 ∧
    ((rxFlags b0 b1 b2 b3 b4 b5 &&& frame.RX_FLAG_PERMISSION) != 0#u8) = b1 ∧
    ((rxFlags b0 b1 b2 b3 b4 b5 &&& frame.RX_FLAG_REQUEST_ID) != 0#u8) = b2 ∧
    ((rxFlags b0 b1 b2 b3 b4 b5 &&& frame.RX_FLAG_COMMSTATUS) != 0#u8) = b3 ∧
    ((rxFlags b0 b1 b2 b3 b4 b5 &&& frame.RX_FLAG_ENCODING) != 0#u8) = b4 ∧
    ((rxFlags b0 b1 b2 b3 b4 b5 &&& frame.RX_FLAG_PAYLOAD) != 0#u8) = b5 := by
  unfold rxFlags
  simp only [frame.RX_FLAG_ID, frame.RX_FLAG_PERMISSION, frame.RX_FLAG_REQUEST_ID,
    frame.RX_FLAG_COMMSTATUS, frame.RX_FLAG_ENCODING, frame.RX_FLAG_PAYLOAD]
  cases b0 <;> cases b1 <;> cases b2 <;> cases b3 <;> cases b4 <;> cases b5 <;> decide

theorem rx_header_clone_spec (h : RxHeader) :
    frame.RxHeader.Insts.CoreCloneClone.clone h = ok h := rfl

theorem rx_header_kind_spec (h : RxHeader) :
    frame.RxHeader.impl.kind h = ok h.kind := rfl

theorem rx_header_priority_spec (h : RxHeader) :
    frame.RxHeader.impl.priority h = ok h.priority := rfl

theorem rx_header_ttl_spec (h : RxHeader) :
    frame.RxHeader.impl.ttl h = ok h.ttl := rfl

theorem rx_header_ttl_ms_spec (h : RxHeader) :
    ∃ r, frame.RxHeader.impl.ttl_ms h = ok r ∧
      (r = none ↔ h.ttl.val = 0) ∧ (∀ t, r = some t → t = h.ttl ∧ 0 < t.val) :=
  UpCoreTime.ttl_ms_new_spec h.ttl

theorem rx_header_id_spec (h : RxHeader) :
    frame.RxHeader.impl.id h =
      ok (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none) := by
  unfold frame.RxHeader.impl.id; simp only [lift, bind_ok]; split_ifs <;> rfl

theorem rx_header_permission_level_spec (h : RxHeader) :
    frame.RxHeader.impl.permission_level h =
      ok (if (h.flags &&& frame.RX_FLAG_PERMISSION) != 0#u8 then some h.permission_level else none) := by
  unfold frame.RxHeader.impl.permission_level; simp only [lift, bind_ok]; split_ifs <;> rfl

theorem rx_header_request_id_spec (h : RxHeader) :
    frame.RxHeader.impl.request_id h =
      ok (if (h.flags &&& frame.RX_FLAG_REQUEST_ID) != 0#u8 then some h.request_id else none) := by
  unfold frame.RxHeader.impl.request_id; simp only [lift, bind_ok]; split_ifs <;> rfl

theorem rx_header_commstatus_spec (h : RxHeader) :
    frame.RxHeader.impl.commstatus h =
      ok (if (h.flags &&& frame.RX_FLAG_COMMSTATUS) != 0#u8 then some h.commstatus else none) := by
  unfold frame.RxHeader.impl.commstatus; simp only [lift, bind_ok]; split_ifs <;> rfl

theorem rx_header_encoding_spec (h : RxHeader) :
    frame.RxHeader.impl.encoding h =
      ok (if (h.flags &&& frame.RX_FLAG_ENCODING) != 0#u8 then some h.encoding else none) := by
  unfold frame.RxHeader.impl.encoding; simp only [lift, bind_ok]; split_ifs <;> rfl

theorem rx_header_payload_len_spec (h : RxHeader) :
    frame.RxHeader.impl.payload_len h =
      ok (if (h.flags &&& frame.RX_FLAG_PAYLOAD) != 0#u8 then some h.payload_len else none) := by
  unfold frame.RxHeader.impl.payload_len; simp only [lift, bind_ok]; split_ifs <;> rfl

theorem rx_header_wire_format_spec (h : RxHeader) :
    frame.RxHeader.impl.wire_format h = ok h.format := rfl

theorem rx_header_empty_spec :
    ∃ h, frame.RxHeader.impl.EMPTY = ok h ∧
      h.kind = none ∧ h.flags = 0#u8 ∧ h.priority = 0#i32 ∧ h.ttl = 0#u32 ∧ h.format = 0#u16 ∧
      frame.RxHeader.impl.id h = ok none ∧
      frame.RxHeader.impl.permission_level h = ok none ∧
      frame.RxHeader.impl.request_id h = ok none ∧
      frame.RxHeader.impl.commstatus h = ok none ∧
      frame.RxHeader.impl.encoding h = ok none ∧
      frame.RxHeader.impl.payload_len h = ok none := by
  obtain ⟨z, hz, _⟩ := ok_of_spec (UpCoreUuid.from_words_spec 0#u64 0#u64)
  let h : RxHeader := {
    id := z, request_id := z, priority := 0#i32, ttl := 0#u32, permission_level := 0#u32,
    commstatus := codeOf .Ok, payload_len := 0#u32, encoding := 0#u16, format := 0#u16,
    kind := none, flags := 0#u8
  }
  refine ⟨h, by simp [frame.RxHeader.impl.EMPTY, hz, status.UStatusCode.impl.OK, from_code_eq, h],
    rfl, rfl, rfl, rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  all_goals simp [h, rx_header_id_spec, rx_header_permission_level_spec, rx_header_request_id_spec,
    rx_header_commstatus_spec, rx_header_encoding_spec, rx_header_payload_len_spec,
    frame.RX_FLAG_ID, frame.RX_FLAG_PERMISSION, frame.RX_FLAG_REQUEST_ID,
    frame.RX_FLAG_COMMSTATUS, frame.RX_FLAG_ENCODING, frame.RX_FLAG_PAYLOAD]

/-- `pack_rx_header` preserves every packed field losslessly across the 6 presence flag bits. -/
theorem pack_rx_header_spec
    (kind : Option attributes.kind.UMessageType) (id : Option uuid.UUID)
    (prio : I32) (ttl : U32) (perm : Option U32)
    (req : Option uuid.UUID) (cs : Option status.UStatusCode)
    (enc : Option attributes.encoding.EncodingId) (plen : Option U32) (fmt : WireFormatId) :
    ∃ h, frame.pack_rx_header (kind, id, prio, ttl, perm) (req, cs, enc, plen, fmt) = ok h ∧
      h.kind = kind ∧ h.priority = prio ∧ h.ttl = ttl ∧ h.format = fmt ∧
      h.flags = rxFlags id.isSome perm.isSome req.isSome cs.isSome enc.isSome plen.isSome ∧
      frame.RxHeader.impl.id h = ok id ∧
      frame.RxHeader.impl.permission_level h = ok perm ∧
      frame.RxHeader.impl.request_id h = ok req ∧
      frame.RxHeader.impl.commstatus h = ok cs ∧
      frame.RxHeader.impl.encoding h = ok enc ∧
      frame.RxHeader.impl.payload_len h = ok plen := by
  obtain ⟨z, hz, _⟩ := ok_of_spec (UpCoreUuid.from_words_spec 0#u64 0#u64)
  have hok : status.UStatusCode.impl.OK = ok (codeOf .Ok) := by
    simp [status.UStatusCode.impl.OK, from_code_eq]
  have hid : (match id with
      | none => do let u ← uuid.UUID.impl.from_words 0#u64 0#u64; ok (u, 0#u8)
      | some v => ok (v, frame.RX_FLAG_ID)) =
      ok (id.getD z, if id.isSome then frame.RX_FLAG_ID else 0#u8) := by
    cases id <;> simp [hz]
  have hperm : (match perm with
      | none => ok (0#u32, 0#u8)
      | some v => ok (v, frame.RX_FLAG_PERMISSION)) =
      ok (perm.getD 0#u32, if perm.isSome then frame.RX_FLAG_PERMISSION else 0#u8) := by
    cases perm <;> rfl
  have hreq : (match req with
      | none => do let u ← uuid.UUID.impl.from_words 0#u64 0#u64; ok (u, 0#u8)
      | some v => ok (v, frame.RX_FLAG_REQUEST_ID)) =
      ok (req.getD z, if req.isSome then frame.RX_FLAG_REQUEST_ID else 0#u8) := by
    cases req <;> simp [hz]
  have hcs : (match cs with
      | none => do let uc ← status.UStatusCode.impl.OK; ok (uc, 0#u8)
      | some v => ok (v, frame.RX_FLAG_COMMSTATUS)) =
      ok (cs.getD (codeOf .Ok), if cs.isSome then frame.RX_FLAG_COMMSTATUS else 0#u8) := by
    cases cs <;> simp [hok]
  have henc : (match enc with
      | none => ok (0#u16, 0#u8)
      | some v => ok (v, frame.RX_FLAG_ENCODING)) =
      ok (enc.getD 0#u16, if enc.isSome then frame.RX_FLAG_ENCODING else 0#u8) := by
    cases enc <;> rfl
  have hplen : (match plen with
      | none => ok (0#u32, 0#u8)
      | some v => ok (v, frame.RX_FLAG_PAYLOAD)) =
      ok (plen.getD 0#u32, if plen.isSome then frame.RX_FLAG_PAYLOAD else 0#u8) := by
    cases plen <;> rfl
  let h : RxHeader := {
    id := id.getD z,
    request_id := req.getD z,
    priority := prio,
    ttl := ttl,
    permission_level := perm.getD 0#u32,
    commstatus := cs.getD (codeOf .Ok),
    payload_len := plen.getD 0#u32,
    encoding := enc.getD 0#u16,
    format := fmt,
    kind := kind,
    flags := rxFlags id.isSome perm.isSome req.isSome cs.isSome enc.isSome plen.isSome
  }
  have hbits := rxFlags_bits id.isSome perm.isSome req.isSome cs.isSome enc.isSome plen.isSome
  refine ⟨h, ?_, rfl, rfl, rfl, rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · unfold frame.pack_rx_header
    simp only [bind_ok, lift]
    change (do
      let (id_v, f_id) ← match id with
        | none => do let u ← uuid.UUID.impl.from_words 0#u64 0#u64; ok (u, 0#u8)
        | some v => ok (v, frame.RX_FLAG_ID)
      let (perm_v, f_perm) ← match perm with
        | none => ok (0#u32, 0#u8)
        | some v => ok (v, frame.RX_FLAG_PERMISSION)
      let (req_v, f_req) ← match req with
        | none => do let u ← uuid.UUID.impl.from_words 0#u64 0#u64; ok (u, 0#u8)
        | some v => ok (v, frame.RX_FLAG_REQUEST_ID)
      let (cs_v, f_cs) ← match cs with
        | none => do let uc ← status.UStatusCode.impl.OK; ok (uc, 0#u8)
        | some v => ok (v, frame.RX_FLAG_COMMSTATUS)
      let (enc_v, f_enc) ← match enc with
        | none => ok (0#u16, 0#u8)
        | some v => ok (v, frame.RX_FLAG_ENCODING)
      let (plen_v, f_len) ← match plen with
        | none => ok (0#u32, 0#u8)
        | some v => ok (v, frame.RX_FLAG_PAYLOAD)
      ok { id := id_v, request_id := req_v, priority := prio, ttl := ttl,
           permission_level := perm_v, commstatus := cs_v, payload_len := plen_v,
           encoding := enc_v, format := fmt, kind := kind,
           flags := f_id ||| f_perm ||| f_req ||| f_cs ||| f_enc ||| f_len }) = ok h
    simp only [hid, hperm, hreq, hcs, henc, hplen, bind_ok]
    rfl
  · rw [rx_header_id_spec]; simp only [h, hbits.1]; cases id <;> rfl
  · rw [rx_header_permission_level_spec]; simp only [h, hbits.2.1]; cases perm <;> rfl
  · rw [rx_header_request_id_spec]; simp only [h, hbits.2.2.1]; cases req <;> rfl
  · rw [rx_header_commstatus_spec]; simp only [h, hbits.2.2.2.1]; cases cs <;> rfl
  · rw [rx_header_encoding_spec]; simp only [h, hbits.2.2.2.2.1]; cases enc <;> rfl
  · rw [rx_header_payload_len_spec]; simp only [h, hbits.2.2.2.2.2]; cases plen <;> rfl

theorem rx_header_from_meta_ref_spec (m : FrameMetaRef) :
    ∃ h, frame.RxHeader.impl.from_meta_ref m = ok h ∧
      h.kind = m.attributes.kind ∧ h.priority = m.attributes.priority ∧
      h.ttl = m.attributes.ttl ∧ h.format = m.format ∧
      frame.RxHeader.impl.id h = ok m.attributes.id ∧
      frame.RxHeader.impl.permission_level h = ok m.attributes.permission_level ∧
      frame.RxHeader.impl.request_id h = ok m.attributes.request_id ∧
      frame.RxHeader.impl.commstatus h = ok m.attributes.commstatus ∧
      frame.RxHeader.impl.encoding h = ok m.attributes.encoding ∧
      frame.RxHeader.impl.payload_len h = ok m.payload_len := by
  unfold frame.RxHeader.impl.from_meta_ref
  simp only [frame_ref_attributes_spec, frame_ref_payload_len_spec, frame_ref_wire_format_spec,
    bind_ok]
  obtain ⟨h, hh, h1, h2, h3, h4, -, h5, h6, h7, h8, h9, h10⟩ :=
    pack_rx_header_spec m.attributes.kind m.attributes.id m.attributes.priority m.attributes.ttl
      m.attributes.permission_level m.attributes.request_id m.attributes.commstatus
      m.attributes.encoding m.payload_len m.format
  exact ⟨h, hh, h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩

theorem rx_header_from_meta_spec {N M : Usize} (m : FrameMeta N M) :
    ∃ h, frame.RxHeader.impl.from_meta m = ok h ∧
      frame.RxHeader.impl.from_meta_ref (frameMetaRefView m) = ok h := by
  obtain ⟨h, hh, -⟩ := rx_header_from_meta_ref_spec (frameMetaRefView m)
  refine ⟨h, ?_, hh⟩
  unfold frame.RxHeader.impl.from_meta
  unfold frame.RxHeader.impl.from_meta_ref at hh
  simpa [frame_attributes_spec, frame_payload_len_spec, frame_wire_format_spec,
    frame_ref_attributes_spec, frame_ref_payload_len_spec, frame_ref_wire_format_spec,
    frameMetaRefView, ownedView, attributes.owned.UAttributes.impl.kind,
    attributes.owned.UAttributes.impl.id, attributes.owned.UAttributes.impl.priority,
    attributes.owned.UAttributes.impl.ttl, attributes.owned.UAttributes.impl.permission_level,
    attributes.owned.UAttributes.impl.request_id, attributes.owned.UAttributes.impl.commstatus,
    attributes.owned.UAttributes.impl.encoding] using hh

theorem rx_header_expiry_status_at_spec (h : RxHeader) (now : time.EpochMs) :
    ∃ s, frame.RxHeader.impl.expiry_status_at h now = ok s ∧
      let optId := if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none
      time.evaluate_expiry optId h.ttl now = ok s := by
  unfold frame.RxHeader.impl.expiry_status_at
  rw [rx_header_id_spec, bind_ok]
  obtain ⟨s, hs, -⟩ := UpCoreTime.evaluate_expiry_spec
    (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none) h.ttl now
  exact ⟨s, hs, hs⟩

theorem rx_header_is_expired_at_spec (h : RxHeader) (now : time.EpochMs) :
    ∃ b, frame.RxHeader.impl.is_expired_at h now = ok b ∧
      (h.ttl.val = 0 → b = false) ∧
      (∀ u, (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none) = some u →
        b = (UpCoreUuid.absUuid u).expired (some (UpCoreUuid.absTtl h.ttl)) now.val) := by
  unfold frame.RxHeader.impl.is_expired_at
  obtain ⟨s, hs, hev⟩ := rx_header_expiry_status_at_spec h now
  obtain ⟨s', hs', hz, -, -, -, hsome⟩ := UpCoreTime.evaluate_expiry_spec
    (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none) h.ttl now
  rw [hev] at hs'; simp only [ok.injEq] at hs'; subst hs'
  rw [hs, bind_ok]
  cases hsc : s with
  | Unbounded =>
    refine ⟨false, rfl, fun _ => rfl, ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hsc] at he; simp [time.ExpiryStatus.impl.is_expired] at he; exact he.symm
  | Live dl rem =>
    refine ⟨false, rfl, fun _ => rfl, ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hsc] at he; simp [time.ExpiryStatus.impl.is_expired] at he; exact he.symm
  | Expired =>
    refine ⟨true, rfl, (fun h0 => by have := hz h0; rw [hsc] at this; cases this), ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hsc] at he; simp [time.ExpiryStatus.impl.is_expired] at he; exact he.symm

theorem rx_header_remaining_ttl_at_spec (h : RxHeader) (now : time.EpochMs) :
    ∃ r, frame.RxHeader.impl.remaining_ttl_at h now = ok r ∧
      ∃ s, frame.RxHeader.impl.expiry_status_at h now = ok s ∧
        time.ExpiryStatus.impl.remaining s = ok r := by
  unfold frame.RxHeader.impl.remaining_ttl_at
  obtain ⟨s, hs, -⟩ := rx_header_expiry_status_at_spec h now
  cases s with
  | Unbounded => exact ⟨none, by simp [hs, time.ExpiryStatus.impl.remaining], .Unbounded, hs, rfl⟩
  | Expired => exact ⟨none, by simp [hs, time.ExpiryStatus.impl.remaining], .Expired, hs, rfl⟩
  | Live dl rem => exact ⟨some rem, by simp [hs, time.ExpiryStatus.impl.remaining], .Live dl rem, hs, rfl⟩

private theorem codeOf_ne_zero (c : status.UCode) (hc : c ≠ .Ok) : (codeOf c).raw ≠ 0#i32 := by
  cases c <;> simp_all [codeOf]

/-- `FrameMeta::decode_attributes_into`: rejects `payload_len > MAX_FRAME_LEN` with `OutOfRange`
before calling the codec (leaving `self` untouched); fails closed (`refusalStatus` + cleared frame)
on codec refusal or encoding/payload mismatch; on success records `checked_len` and `codec.wire_format`
and establishes `FrameWf`. -/
theorem frame_decode_attributes_into_spec {W : Type} {N M : Usize}
    (inst : wire.WireCodec W (attributes.owned.UAttributes N M))
    (self : FrameMeta N M) (codec : W) (bytes : Slice U8) (payload_len : Option Usize)
    (hdec : ∃ r u, inst.decode_into codec bytes self.attributes = ok (r, u))
    (hfmt : ∃ fmt, inst.wire_format codec = ok fmt) :
    ∃ r out, frame.FrameMeta.impl.decode_attributes_into inst self codec bytes payload_len =
        ok (r, out) ∧
      ((∃ n ∈ payload_len, 4294967295 < n.val) →
        r = .Err (codeOf .OutOfRange) ∧ out = self) ∧
      (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
      (r = .Ok () → FrameWf out ∧ out.payload_len.map (·.val) = payload_len.map (·.val)) := by
  have hmax := max_frame_len_val
  have hbody : ∀ (hover : ¬ ∃ n ∈ payload_len, 4294967295 < n.val),
      ∃ r out,
        (do
          let (r, u) ← inst.decode_into codec bytes self.attributes
          match r with
          | core.result.Result.Ok _ =>
            let o ← attributes.owned.UAttributes.impl.encoding u
            let b := core.option.Option.is_some o
            let r1 ← frame.checked_len payload_len b
            match r1 with
            | core.result.Result.Ok checked =>
              let wfi ← inst.wire_format codec
              ok (core.result.Result.Ok (),
                ({ attributes := u, payload_len := checked, format := wfi } : FrameMeta N M))
            | core.result.Result.Err refusal =>
              let self1 ← frame.FrameMeta.impl.clear { self with attributes := u }
              ok (core.result.Result.Err refusal, self1)
          | core.result.Result.Err refusal =>
            let self1 ← frame.FrameMeta.impl.clear { self with attributes := u }
            let b ← status.UStatusCode.impl.is_ok refusal
            if b then do
              let st ← status.UStatusCode.impl.INTERNAL
              ok (core.result.Result.Err st, self1)
            else ok (r, self1)) = ok (r, out) ∧
        ((∃ n ∈ payload_len, 4294967295 < n.val) →
          r = .Err (codeOf .OutOfRange) ∧ out = self) ∧
        (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
        (r = .Ok () → FrameWf out ∧ out.payload_len.map (·.val) = payload_len.map (·.val)) := by
    intro hover
    obtain ⟨rd, u, hrd⟩ := hdec
    cases rd with
    | Err refusal =>
      by_cases hok : refusal.raw = 0#i32
      · refine ⟨.Err (codeOf .Internal), clearedFrame { self with attributes := u },
          by simp [hrd, frame_clear_spec, status.UStatusCode.impl.is_ok, hok,
            status.UStatusCode.impl.INTERNAL, from_code_eq],
          fun h => absurd h hover,
          (fun e he => by cases he; exact codeOf_ne_zero .Internal (fun h => by cases h)),
          (fun h => by cases h)⟩
      · refine ⟨.Err refusal, clearedFrame { self with attributes := u },
          by simp [hrd, frame_clear_spec, status.UStatusCode.impl.is_ok, hok],
          fun h => absurd h hover,
          (fun e he => by cases he; exact hok),
          (fun h => by cases h)⟩
    | Ok a =>
      cases a
      obtain ⟨lr, hlr, ho⟩ := checked_len_spec payload_len (u.encoding.map absU16)
      rw [Option.isSome_map] at hlr
      cases lr with
      | Err refusal =>
        have hne : refusal.raw ≠ 0#i32 := by
          unfold LenOut at ho
          by_cases h1 : ∃ n ∈ payload_len, 4294967295 < n.val
          · rw [ite_eq_left h1] at ho; cases ho; exact codeOf_ne_zero .OutOfRange (fun h => by cases h)
          · rw [ite_eq_right h1] at ho
            by_cases h2 : (bodyOf (Option.map absU16 u.encoding) (Option.map (·.val) payload_len)).bodyValid = true
            · rw [ite_eq_left h2] at ho; obtain ⟨_, hbad, _⟩ := ho; cases hbad
            · rw [ite_eq_right h2] at ho; cases ho; exact codeOf_ne_zero .InvalidArgument (fun h => by cases h)
        exact ⟨.Err refusal, clearedFrame { self with attributes := u },
          by simp [hrd, attributes.owned.UAttributes.impl.encoding, hlr, frame_clear_spec],
          fun h => absurd h hover,
          (fun e he => by cases he; exact hne),
          (fun h => by cases h)⟩
      | Ok checked =>
        obtain ⟨fmt, hfm⟩ := hfmt
        refine ⟨.Ok (), { attributes := u, payload_len := checked, format := fmt },
          by simp [hrd, attributes.owned.UAttributes.impl.encoding, hlr, hfm],
          fun h => absurd h hover,
          (fun _ h => by cases h),
          fun _ => ?_⟩
        refine ⟨?_, ?_⟩
        · unfold FrameWf
          have := ho.wf
          simpa [ownedView, absView] using this
        · unfold LenOut at ho
          rw [ite_eq_right hover] at ho
          split_ifs at ho with hb
          · obtain ⟨l', hl', he⟩ := ho; cases hl'; exact he
  unfold frame.FrameMeta.impl.decode_attributes_into
  cases payload_len with
  | none =>
    simp only [bind_ok, Bool.false_eq_true, ↓reduceIte]
    exact hbody (by simp)
  | some len =>
    by_cases hgt : len > frame.MAX_FRAME_LEN
    · refine ⟨.Err (codeOf .OutOfRange), self,
        by simp [hgt, from_code_eq],
        fun _ => ⟨rfl, rfl⟩,
        (fun e he => by cases he; exact codeOf_ne_zero .OutOfRange (fun h => by cases h)),
        (fun h => by cases h)⟩
    · simp only [bind_ok, hgt, decide_false, Bool.false_eq_true, ↓reduceIte]
      exact hbody (by
        rintro ⟨n, hn, hlt⟩
        cases hn
        have : len.val ≤ 4294967295 := by scalar_tac
        omega)

theorem response_from_header_spec (id : uuid.UUID) (request : RxHeader)
    (method : attributes.endpoint.MethodAddress) (caller : attributes.endpoint.ReplyAddress) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.response_from_header id request method caller = ok r ∧
      ∀ v, r = .Ok v →
        request.kind = some .Request ∧
        rpcPriority (absI32 request.priority) = true ∧
        request.ttl ≠ 0#u32 ∧
        (request.flags &&& frame.RX_FLAG_ID) != 0#u8 ∧
        (UpCoreUuid.absUuid request.id).isV7 = true ∧
        (UpCoreUuid.absUuid id).isV7 = true ∧
        UpCoreUuid.absUuid id ≠ UpCoreUuid.absUuid request.id ∧
        (absView v).kind = .response ∧
        (absView v).id = some (UpCoreUuid.absUuid id) ∧
        (absView v).requestId = some (UpCoreUuid.absUuid request.id) ∧
        (absView v).source = some (UpCoreUri.absUUri method.address) ∧
        (absView v).sink = some (UpCoreUri.absUUri caller.address) ∧
        (absView v).priority = absI32 request.priority ∧
        (absView v).ttl = absU32 request.ttl := by
  unfold attributes.endpoint.UAttributesRef.impl.response_from_header
  rw [rx_header_kind_spec, bind_ok]
  cases hk : request.kind with
  | none => exact ⟨.Err .NotRequest, rfl, fun _ h => by cases h⟩
  | some ut =>
    cases ut with
    | Publish => exact ⟨.Err .NotRequest, rfl, fun _ h => by cases h⟩
    | Response => exact ⟨.Err .NotRequest, rfl, fun _ h => by cases h⟩
    | Notification => exact ⟨.Err .NotRequest, rfl, fun _ h => by cases h⟩
    | Request =>
      dsimp only
      rw [rx_header_priority_spec, bind_ok, is_rpc_priority_eq, bind_ok]
      by_cases hprio : rpcPriority (absI32 request.priority) = true
      · rw [hprio, ite_eq_left rfl, rx_header_ttl_spec, bind_ok]
        by_cases httl : request.ttl = 0#u32
        · rw [ite_eq_left httl]
          exact ⟨.Err .MissingTtl, rfl, fun _ h => by cases h⟩
        · rw [ite_eq_right httl, rx_header_id_spec, bind_ok]
          by_cases hfid : ((request.flags &&& frame.RX_FLAG_ID) != 0#u8) = true
          · rw [ite_eq_left hfid]
            dsimp only
            rw [uuid_is_uprotocol_eq request.id, bind_ok]
            by_cases hreqid : (UpCoreUuid.absUuid request.id).isV7 = true
            · rw [hreqid, ite_eq_left rfl, uuid_is_uprotocol_eq id, bind_ok]
              by_cases hid : (UpCoreUuid.absUuid id).isV7 = true
              · rw [hid, ite_eq_left rfl, same_uuid_const_spec, bind_ok]
                by_cases hsame : UpCoreUuid.absUuid id = UpCoreUuid.absUuid request.id
                · rw [decide_eq_true hsame, ite_eq_left rfl]
                  exact ⟨.Err .InvalidId, rfl, fun _ h => by cases h⟩
                · rw [decide_eq_false hsame, ite_eq_right Bool.false_ne_true]
                  simp only [attributes.header.UAttributesRef.impl.empty, bind_ok]
                  refine ⟨_, rfl, ?_⟩
                  intro v hv
                  cases hv
                  exact ⟨trivial, trivial, httl, hfid, trivial, trivial, hsame, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
              · rw [Bool.not_eq_true] at hid
                rw [hid, ite_eq_right Bool.false_ne_true]
                exact ⟨.Err .InvalidId, rfl, fun _ h => by cases h⟩
            · rw [Bool.not_eq_true] at hreqid
              rw [hreqid, ite_eq_right Bool.false_ne_true]
              exact ⟨.Err .InvalidRequestId, rfl, fun _ h => by cases h⟩
          · rw [ite_eq_right hfid]
            exact ⟨.Err .MissingRequestId, rfl, fun _ h => by cases h⟩
      · rw [Bool.not_eq_true] at hprio
        rw [hprio, ite_eq_right Bool.false_ne_true]
        exact ⟨.Err .PriorityBelowRpc, rfl, fun _ h => by cases h⟩

/-! ## Access class, lease evidence, and finite drain profile -/

theorem loan_access_class_clone_spec (a : frame.LoanAccessClass) :
    frame.LoanAccessClass.Insts.CoreCloneClone.clone a = ok a ∧
    frame.LoanAccessClass.Insts.CoreMarkerCopy.cloneInst.clone a = ok a :=
  ⟨rfl, rfl⟩

theorem lease_evidence_clone_spec (ev : frame.LeaseEvidence) :
    frame.LeaseEvidence.Insts.CoreCloneClone.clone ev = ok ev ∧
    frame.LeaseEvidence.Insts.CoreMarkerCopy.cloneInst.clone ev = ok ev :=
  ⟨rfl, rfl⟩

theorem drain_profile_clone_spec (p : frame.DrainProfile) :
    frame.DrainProfile.Insts.CoreCloneClone.clone p = ok p ∧
    frame.DrainProfile.Insts.CoreMarkerCopy.cloneInst.clone p = ok p :=
  ⟨rfl, rfl⟩

/-- Map an `AdmissionPath` to its receive `LoanAccessClass`. -/
def pathAccessClass : frame.AdmissionPath → frame.LoanAccessClass
  | .DirectTrustedSealed => .Held
  | .SnapshotUntrustedWriter => .SourceAccess

theorem admission_path_loan_access_class_spec (p : frame.AdmissionPath) :
    frame.AdmissionPath.impl.loan_access_class p = ok (pathAccessClass p) := by
  cases p <;> rfl

theorem route_setup_loan_access_class_spec (s : frame.RouteSetup) :
    frame.RouteSetup.impl.loan_access_class s = ok (pathAccessClass s.path) := by
  unfold frame.RouteSetup.impl.loan_access_class
  exact admission_path_loan_access_class_spec s.path

/-- Validity predicate for `LeaseEvidence`: nonzero power-of-two alignment,
`initialized_len ≤ extent`, and any non-zero `payload_base` aligned to `payload_align`
without address overflow across `extent`. -/
def evidenceBaseOk (ev : frame.LeaseEvidence) : Bool :=
  if ev.payload_base = 0#usize then true
  else
    let align_mask := core.num.Usize.wrapping_sub (UScalar.cast .Usize ev.payload_align) 1#usize
    if (ev.payload_base &&& align_mask) = 0#usize then
      (Usize.checked_add ev.payload_base (UScalar.cast .Usize ev.extent)).isSome
    else false

def evidenceValid (ev : frame.LeaseEvidence) : Bool :=
  (ev.payload_align != 0#u32) &&
    ((ev.payload_align &&& core.num.U32.wrapping_sub ev.payload_align 1#u32) == 0#u32) &&
    decide (ev.initialized_len ≤ ev.extent) &&
    evidenceBaseOk ev

theorem lease_evidence_is_valid_spec (ev : frame.LeaseEvidence) :
    frame.LeaseEvidence.impl.is_valid ev = ok (evidenceValid ev) := by
  unfold frame.LeaseEvidence.impl.is_valid evidenceValid evidenceBaseOk
  have halign :
      (if ev.payload_align != 0#u32 then do
         let i ← lift (core.num.U32.wrapping_sub ev.payload_align 1#u32)
         let i1 ← lift (ev.payload_align &&& i)
         ok (i1 = 0#u32)
       else ok false) =
      ok ((ev.payload_align != 0#u32) &&
          ((ev.payload_align &&& core.num.U32.wrapping_sub ev.payload_align 1#u32) == 0#u32)) := by
    by_cases h0 : ev.payload_align = 0#u32
    · simp [h0]
    · simp only [h0, bne_iff_ne, ne_eq, not_false_eq_true, ↓reduceIte, lift, bind_ok]
      have h0' : ¬ ev.payload_align.val = 0 := fun hv => h0 (UScalar.eq_of_val_eq hv)
      by_cases hp : (ev.payload_align &&& core.num.U32.wrapping_sub ev.payload_align 1#u32) = 0#u32 <;>
        simp [h0', hp]
  have hbase :
      (if ev.payload_base = 0#usize then ok true
       else do
         let i ← lift (UScalar.cast .Usize ev.payload_align)
         let align_mask ← lift (core.num.Usize.wrapping_sub i 1#usize)
         let i1 ← lift (ev.payload_base &&& align_mask)
         if i1 = 0#usize then
           let i2 ← lift (UScalar.cast .Usize ev.extent)
           let o ← lift (Usize.checked_add ev.payload_base i2)
           ok (core.option.Option.is_some o)
         else ok false) =
      ok (if ev.payload_base = 0#usize then true
          else
            let align_mask := core.num.Usize.wrapping_sub (UScalar.cast .Usize ev.payload_align) 1#usize
            if (ev.payload_base &&& align_mask) = 0#usize then
              (Usize.checked_add ev.payload_base (UScalar.cast .Usize ev.extent)).isSome
            else false) := by
    by_cases hb0 : ev.payload_base = 0#usize
    · simp [hb0]
    · simp only [hb0, ↓reduceIte, lift, bind_ok]
      by_cases hmask : (ev.payload_base &&&
          core.num.Usize.wrapping_sub (UScalar.cast .Usize ev.payload_align) 1#usize) = 0#usize
      · simp only [hmask, ↓reduceIte, core.option.Option.is_some]
      · simp [hmask]
  rw [halign, bind_ok, hbase, bind_ok]
  cases ((ev.payload_align != 0#u32) &&
      ((ev.payload_align &&& core.num.U32.wrapping_sub ev.payload_align 1#u32) == 0#u32)) with
  | false => simp
  | true =>
    by_cases hle : ev.initialized_len ≤ ev.extent <;> simp [hle]

end UpCoreTransport
