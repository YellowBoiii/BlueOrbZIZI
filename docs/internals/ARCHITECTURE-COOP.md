# ARCHITECTURE-COOP — comment le runtime coop consomme les structures du jeu

Fichiers : `tools/blueorb/src/zakuro_coop.rs` (runtime + échantillonnage mémoire), `zakuro_coop_pk6.rs` (PK6, chiffrement), `zakuro_coop_social.rs` (demandes, échanges, allié) ; copiés par `enhancer.rs` dans
`crates/zakuro/src/coop*.rs` du SDK. Réseau : `crates/zakuro-core/src/room.rs`. [VÉRIFIÉ statique: NOTES.md + lecture du code]

## 1. Flux par frame (`CoopRuntime::sample_game`)

```
run_frame() ──> sample_game(memory)
   sample_oras_world():
     1. trouve GameManager : slot hint 0x62F7C4 (validate_gm_slot_mode) sinon balayage 0x580000..0x780000
     2. lit DataManager (GM+0x1C), MapManager (GM+0x48), zone (DM+0x124 vs MM+0xF0)
     3. party: read_party_summary (team = DM+0x14, count = team+0x18, PK6 déchiffré)
     4. model manager = DM+0x20 ; find_player_model (balayage d'offsets 0x3600..0x3780, puis 0x1450..0x1540, puis 0..0x4000)
        + find_models_base_by_vtable (balayage des mappings du tas pour 0x5DF370)
     5. position joueur (+0x114 puis +0xEC), yaw (+0x1C/+0x24), "speed" (+0x28/+0x30)
     6. caméra: MM+0x100 -> renderer, +0xAA4/+0xAB8 -> caméra stéréo, +0x34 vue, +0x98 -> caméra gauche, balayage proj 0..0x180
     7. in_cutscene: EventManager GM+0x18 ; in_battle: is_battle_active(0x08C69214+0x38/+0x3C)
   ──> envoi room (présence toutes les 50 ms, party 900 ms, cutscene heartbeat) ; réception CoopEvent
   ──> warp en attente (trigger_map_warp puis teleport_player_coords), double combat (apply_double_battle_format),
       "native 3D NPC sync" (détournement d'un PNJ: écrit +0x10, positions +0x94/+0xC0/+0xEC/+0x114, facing +0x1C)
   ──> rendu: egui `render_overworld_coop` dessine des avatars 2D (projection via la caméra lue ou de secours)
```

## 2. Table de vérification de **chaque** offset/constante utilisé

Statut : ✅ = vérifié en live (cette session) ; ⚠️ = vrai mais mal interprété ; ❌ = faux/inefficace ; ❓ = non vérifié.

| # | Constante (code coop) | Statut | Détail / preuve |
|---|---|---|---|
| 1 | GM slot `0x0062F7C4` | ✅ | `*(0x62F7C4)` = 0x08C650B4, constructeur 0x106ECC |
| 2 | `GM+0x1C` = DataManager | ✅ | 0x08C6A770 ; contient SaveData*, PlayerWork, équipe… |
| 3 | `GM+0x48` = MapManager | ✅ | change par zone (0x8248DD4 → 0x824B144) |
| 4 | `DM+0x14` = équipe ; `team+0x18` = compteur ; `team[i]` pointeurs ; `param+4` core, `param+8` stats | ✅ | `PokemonParam` vptr 0x5DE6AC ; pas 0x1E4 ; PK6 chiffré (EC en tête) |
| 5 | `DM+0x124` zone (u16) | ⚠️ | c'est le champ zone du `PlayerWork` embarqué (DM+0x120) ; valeur correcte (265, 14) |
| 6 | `MM+0xF0` zone (u32) | ✅ | 265 / 14 |
| 7 | `MM+0xF8 = 0xFFFF` « prochaine carte inactive » | ⚠️ | vaut 0xFFFF au repos mais est remis à 0xFFFF chaque frame ; **écrire une zone ne téléporte pas** (§3 de `06`) |
| 8 | `trigger_map_warp` (écrit MM+0xF8/+0xFC) | ❌ | aucun effet (240 frames, 3 zones testées) |
| 9 | `DM+0x20` gestionnaire de modèles | ✅ | 0x08D1AD4C |
| 10 | base tableau MoveModel = `*(DM+0x20 + 0x369C)` | ✅ | le balayage 0x3600..0x3780 le trouve ; offset 0x369C ; adresse stable inter-zones |
| 11 | stride `0xAB0`, 32 slots, vtable `0x005DF370` | ✅ | 32 hits `find32` |
| 12 | `+0x04` flags, bit 0 = vivant | ✅ | |
| 13 | `+0x0C == 0xFF` = joueur | ✅ | index variable (3 puis 11) |
| 14 | `+0x0E` « obj code » (filtre 1..260) | ❌ | c'est l'ID de zone → rejette tous les PNJ en zone > 260 (Centre 265 : 0 PNJ). |
| 15 | `+0x10` « move code » | ❌ | c'est l'ID de modèle (joueur F = 0xAB) ; l'écrire à 0 modifie le modèle |
| 16 | positions `+0x94`, `+0xC0` | ⚠️ | ce sont des coordonnées de **tuile** (monde/18), pas monde ; le détournement y écrit des coordonnées monde |
| 17 | positions `+0xEC` (monde), `+0x114` (dessin) | ✅ | = (423,2,369) = `status` P |
| 18 | facing `+0x1C`/`+0x24` | ✅ | yaw = atan2(x,z) correct |
| 19 | « speed » `hypot(+0x28,+0x30)` | ❌ | toujours ≈1 (vecteur unitaire) |
| 20 | Événement : `EM=GM+0x18` ; `EM+4==GM` ; `*(EM)` / `*(EM+8)` non nuls | ⚠️ | `EM+4==GM` ✅ ; `*(EM)` = événement courant ✅ (non nul avec le menu X) ; `*(EM+8)` jamais vu non nul ; donc « cutscene » inclut les menus |
| 21 | `ORAS_BATTLE_MAIN_PROCESS 0x08C69214`, `+0x38`, `+0x3C`, `cfg+0x4C` | ❓ | zone de 0x300 octets à 0 au repos ; classe `battle::Process` inexistante dans le RTTI (voir `05`) |
| 22 | `apply_double_battle_format` : `cfg+0x00/+0x01/+0x50/+0x54/+0x58/+0xB0/+0xB2/+0xB3`, `opp_team+0x18` | ❓ | non observé |
| 23 | renderer `MM+0x100` | ✅ | 0x082860B0 |
| 24 | `renderer+0xAA4` caméra stéréo | ✅ | `field::FieldStereoCamera` ; `+0xAB8` = 0 |
| 25 | caméra: vue 3×4 à `sc+0x34` | ❌ | matrice identité → `validate_view_matrix` échoue → caméra de secours |
| 26 | `sc+0x98` caméra gauche | ✅ (nature) | `gfl::grp::g3d::Camera` ; projection non trouvée par balayage 0..0x180 |
| 27 | `is_heap_ptr` : 0x08000000–0x10000000, 0x14000000–0x1C000000, 0x30000000–0x40000000 | ✅ | tas app 0x08000000+0xDF0000, linéaire 0x14000000+0x2B48000 observés |
| 28 | balayage `0x00580000..0x00780000` du slot GM | ✅ (le hint suffit) | slot dans `.data` à 0x62F7C4 |
| 29 | `read_party_summary` repli `param+8 -> +4/+8/+0xA` | ❓ | non utilisé (le PK6 fournit niveau/PV) |
| 30 | AvatarPalette, LAN 24874/24873 | n/a | pas des structures du jeu |

## 3. Leçons et remplacements recommandés (à implémenter par les autres agents, non faits ici)

1. Présence joueur : lire `PlayerWork` (DM+0x120…) : zone, direction, position, sans scanner MoveModel (voir `03` §3).
2. Filtre PNJ : tester `u16@+0x0E == zone courante` au lieu de `1..=260`.
3. Cutscene : classe de l'événement courant (`vptr(*(EM))`) ; exclure `EventFieldMenu` si on veut le menu « libre ».
4. Warp : ne pas écrire MM+0xF8 ; chercher un événement MapChange.
5. Caméra : ne pas lire sc+0x34 ; ou calculer la vue à partir d'uniformes GPU.
6. Détournement de PNJ : n'écrire que +0xEC/+0x114 (et +0x1C), jamais +0x10, et restaurer.
