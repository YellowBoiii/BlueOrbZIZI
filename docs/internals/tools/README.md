# tools — scripts d'analyse (Python 3, capstone)
Ordre : extract.py (NCSD→ExeFS) → blz.py (code.bin) → exh.py → romfs.py (CROs) → cro.py/img.py → rtti.py, vt.py → build_db.py, build_names.py, build_ctor.py → export_syms.py, export_classes.py, gen_fmap.py.
Outils : armdis.py (désassembleur capstone), xref.py, sweep.py, slots.py, accessors.py, dem.py (demangler).
Live (harness BLUEORB_AUTOMATION) : g.py (helpers rd/u32/wr/pos/warp), walk.py, cls.py (vptr -> classe).
Les chemins sont ceux du scratchpad de l'auteur : à adapter. Le patch du harnais (dump/maps/find32/wr) est dans le scratchpad `sdk_docs/crates/zakuro/src/automation.rs` (build-dir uniquement).
