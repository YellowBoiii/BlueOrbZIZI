# 01 — Recompilation, exécution et retrouver une fonction

## 1. Chaîne de production

1. `blueorb` (outil Rust, `tools/blueorb`) clone le SDK zakuro (`build/recomp_sdk/zakuro`) et la recompilatrice
   `build/recomp_sdk/3dsrecomp` (README : « static recompiler for Nintendo 3DS games », fait pour zakuro). [VÉRIFIÉ statique: fichiers du dépôt]
2. `3dsrecomp build <rom>` lit le code de l'exécutable (`.code`) **et de chaque module CRO**, trouve les fonctions (entry point, appels, exports,
   relocations, pointeurs dans les données, imports entre modules, puis heuristique de début de fonction), génère du **C niveau registres ARM**
   (pas de noms, pas de types) et le compile en une DLL. [PUBLIC: `build/recomp_sdk/3dsrecomp/README.md`, `docs/interface.md`]
3. Artefacts intermédiaires (lecture seule pour les agents) : `dist/BlueOrb/BlueOrb/cache/3dsrecomp/000400000011C400/`
   - `code000.c … code520.c` (~1,2 Mo chacun), `.o` correspondants ; `entries.c` (27 Mo : tables d'entrées triées par adresse + table des 145 modules) ;
   - `functions.h` (prototypes exe), `m001_functions.h … m145_functions.h` (un par module) ; `natives.c`, `overrides.h`, `recomp.h` ;
   - `000400000011C400.dll` (269 Mo) et `.pdb` (816 Mo : noms `f_XXXXXXXX` utilisables dans un débogueur natif).
   - La DLL installée que zakuro charge est `dist/BlueOrb/BlueOrb/build/000400000011C400.dll`, à côté de `000400000011C400.hints`
     (95 Ko, adresses où zakuro a dû **interpréter** au lieu d'exécuter du C : la prochaine compilation les intègre). [VÉRIFIÉ statique]
4. Au lancement : `zakuro_core::loader` log `running recompiled code from …dll, 182144 entry points, 145 modules`. [VÉRIFIÉ live: zakuro.log]

## 2. Noms de fonctions dans le C généré

| Cas | Nom C | Exemple |
|---|---|---|
| exécutable, ARM | `f_<ADR8>` | `f_0011F8C0` = constructeur de `field::mmodel::MoveModel` |
| exécutable, Thumb | `t_<ADR8>` (adresse sans le bit 0) | `t_00100014` |
| module n° NNN | `mNNN_f_<OFFSET8>` / `mNNN_t_…` | `m029_f_00046F34` : **offset dans le fichier .cro**, pas une adresse invitée |

Les modules sont numérotés dans l'ordre alphabétique de `recomp_modules[]` dans `entries.c` (m001 = DllBackGround, m003 = DllBattle,
m029 = DllField, m031 = DllFieldDemo…). Table complète : `symbols/function_starts.csv` (colonne `module`). [VÉRIFIÉ statique: entries.c]

Compte de fonctions (débuts de fonction connus de la recompilatrice) : exe 26 389 ; DllField 9 561 ; total 74 243. [VÉRIFIÉ statique: functions.h]

**Trouver une fonction par adresse** : `grep -l "f_0011F8C0(" cache/3dsrecomp/000400000011C400/code*.c` puis lire la définition
(`/* 0011F8C0 E59F10E8 */` en commentaire devant chaque instruction : adresse + mot ARM). Pour un module, l'adresse invitée
= **base de chargement du module + offset**. Pour une adresse hors fonction connue, zakuro retombe sur son interpréteur (voir `.hints`).

## 3. Mémoire invitée → hôte

- Le code généré accède à la mémoire par des tables de pages 4 Kio : `ctx->read_pages[addr>>12]` / `write_pages` (pointeur hôte par page,
  nul si l'hôte doit gérer l'accès). [VÉRIFIÉ statique: `abi/recomp.h`, `Context`]
- Côté zakuro, `zakuro_core::memory::Memory` expose `read_bytes`, `write_bytes`, `is_readable`, `is_writable`, `mappings()`. Le runtime coop
  l'utilise tel quel (`sample_game(&mut game.system.memory, …)`). [VÉRIFIÉ statique: `crates/zakuro-core/src/memory/mod.rs`]
- Plan mémoire vivant (commande `maps` du harnais, instance dans Slateport) : [VÉRIFIÉ live]

(Les plages et tailles sont observées ; le rôle des plages hors exe/tas/modules est **[DÉDUIT]** de la carte mémoire 3DS standard [PUBLIC: 3dbrew Memory layout].)

| Plage invitée | Taille | Contenu |
|---|---|---|
| 0x00100000 | 0x47A000 | `.text` (code ARM/Thumb de l'exécutable) |
| 0x0057A000 | 0x72000 | `.rodata` (vtables, typeinfo RTTI, chaînes) |
| 0x005EC000 | 0x44000 | `.data` |
| 0x00630000 | 0x7F000 | `.bss` (singletons globaux : 0x62F7C0…0x631xxx) |
| 0x006F3000 | 0x122000 | zone des modules CRO « gros » (DllField/DllSequence s'y chargent, un à la fois) |
| 0x00838000 | 0x3000 | petits modules (p. ex. DllUSPokecen) |
| 0x01307000 | 0x9000 | module statique `|static|` (table d'export de l'exe : 462 symboles) |
| 0x08000000 | 0xDF0000 | **tas applicatif** (GameManager, DataManager, équipe, MoveModel…) |
| 0x0FFC0000 | 0x40000 | pile |
| 0x10000000 | 0x1000 | TLS/pile (haut de pile 0x10000000) |
| 0x14000000 | 0x2B48000 | **tas linéaire** (caméras, GPU buffers, `CTRExpHeap` à 0x14000000) |
| 0x1A002000 | 0x25C000 | police partagée (créée par zakuro) |
| 0x1F000000 | 0x600000 | VRAM |
| 0x1FF00000… | | registres/ shared mem (config, HID…) |

Segments de l'exe (en-tête exheader de la ROM OR) : text 0x100000 (0x479604 octets), rodata 0x57A000 (0x71A14), data 0x5EC000 (+bss),
`code.bin` décompressé fait 0x530000 octets = text 0x47A000 + ro 0x72000 + data 0x44000 (offset fichier + 0x100000 = adresse invitée pour les trois). [VÉRIFIÉ statique]

## 4. Modules CRO

- 145 `.cro` + `static.crs` dans le RomFS (`rom:/DllField.cro`…). Extraction : `tools/romfs.py`. [VÉRIFIÉ statique]
- Chargés par `RoManager` (singleton `0x62F824`, classe `gfl::ro::RoManager`) via `ldr:ro` ; zakuro log : `ldr:ro: static module '|static|' at 0x01307000 exports 462 named symbols`
  et `recompiled code for DllField runs at 0x006F3000`, `DllSequence 0x006F3000`, `DllBackGround 0x00718000`, `DllFieldDemo 0x00722000`,
  `DllTitle 0x00728000`, `DllStrInput 0x00724000`, `DllLangSelect 0x006F3000`, `DllSangoIntro 0x00718000`, `DllUSPokecen 0x00838000`. [VÉRIFIÉ live: zakuro.log]
- Les CRO sont **sans symboles** (2 exports : `nnroControlObject_` et parfois `_ZN9xy_system2bg6System13SetIsCallDrawEb`) mais **avec RTTI**. [VÉRIFIÉ statique]
- Les modules lient leurs appels vers l'exe par des « imports anonymes » (table patch) ; ce sont ces patches que `tools/img.py` applique pour résoudre les pointeurs.
- `DllField` : fichier 0x143000 o. ; segments : code 0x180–0xF03F0, rodata 0xF1000 (+0x1D9A0), data 0x141678, bss 0xCAC. Fonction du module
  à l'adresse invitée = `0x6F3000 + offset` tant que DllField est la configuration chargée.

## 5. RTTI : nommer une classe depuis un pointeur

C++ avec RTTI activée (Itanium/ARM EABI, compilateur NintendoWare). Chaque objet polymorphe commence par un **vptr** = adresse de début des entrées de la vtable ;
`vptr[-4]` = pointeur `type_info`, `type_info[1]` = chaîne mangled. [VÉRIFIÉ statique: 1 747 typeinfo dans l'exe, 3 598 au total avec les modules]

- Exemple vérifié : `MoveModel` vtable = **0x005DF370** (`vptr[-4]` → typeinfo 0x5C4258, nom `N5field6mmodel9MoveModelE`, base `field::mmodel::MoveModelBase`
  typeinfo 0x5C424C, vtable 0x5DF360, dont la base est `proj::motion::TerrainInterface`). Seulement 2 entrées virtuelles (destructeurs). [VÉRIFIÉ statique]
- Pour classer un objet du tas en live : `cname(u32(obj))` avec `symbols/classes.csv` (modules : vtable = base + offset). Les objets sans vptr (GameManager,
  DataManager, équipe…) sont des structs non polymorphes : leur classe est inconnue, seul leur contenu parle.
- Vérifié live : le `FieldStereoCamera` à 0x14E342C0 a vptr 0x007FA5EC = 0x6F3000 + 0x1075EC = vtable de `field::FieldStereoCamera` dans DllField. [VÉRIFIÉ live]

## 6. Sources lisibles ?

Le code recompilé est **du C mécanique** (registres `reg14_`, `ctx->r[…]`, labels `L_0011F8C0`), pas du code source d'origine : ni noms de variables, ni types. Seul le RTTI,
les chaînes d'assertion (chemins `c:\home\gflib_cpp_final\…`, `c:\home\sango_project\prog\src/system/motion/Motion.cpp`) et la table d'export statique donnent des noms.
Ce document + `symbols/` comblent ce manque pour ~20 700 fonctions (voir FUNCTION-MAP.md). [VÉRIFIÉ statique]

Le dépôt contient aussi `config/symbols.txt` (14 869 symboles auto-générés par `blueorb analyze`) mais pour **Alpha Sapphire** et **tous auto-nommés** (`func_XXXXXXXX`) : sans valeur pour OR. [VÉRIFIÉ statique]

## 7. Overrides / natives

`overrides/blueorb_overrides.c` est vide (exemple en commentaire). Le build cache contient 4 `override_0x…` (0x00131FE0, 0x0015EC10, 0x0016FB48, 0x00300754) :
il s'agit **[DÉDUIT]** des « natives » de 3dsrecomp (fonctions libc exécutées côté hôte, `recomp_natives`, cf. `docs/overrides.md`), pas de modifications du jeu. [VÉRIFIÉ statique: présence dans functions.h]
