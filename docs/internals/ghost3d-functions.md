# Carte des fonctions — ghost 3D (agent ghost3d)

Niveaux de preuve : **VÉRIFIÉ** (observé dans le jeu en marche / lu dans le code source du SDK), **DÉDUIT** (hypothèse non encore testée).

## Émulateur (SDK zakuro, code source Rust lisible — pas de devinette)
| Nom | Emplacement | Rôle | Preuve |
|---|---|---|---|
| `Gpu::draw` | `crates/zakuro-gpu/src/lib.rs` (~l.1090) | Exécuté pour chaque draw call 3DS : `renderer.draw`, `prepare_shaders`, `interpolation.draw`, `raster::draw` (logiciel OU Vulkan matériel) | VÉRIFIÉ (code lu) |
| `Gpu::swap_uniforms` | idem | Échange les 96 `vec4` d'uniforms flottants du vertex shader (`vertex_shader.float_uniforms`) — mécanisme réutilisé pour le fantôme | VÉRIFIÉ (code lu) |
| `Pass::{Real,Twinned,Twin}` | `raster.rs` l.1452 | `Twin` ne dessine QUE dans les twins d'interpolation et ne fait rien en logiciel → inutilisable pour le fantôme ; on utilise `Real` | VÉRIFIÉ (code lu : hardware.rs l.3753, raster.rs l.3178) |
| `hardware.draw` / `stage_shading` | `raster/hardware.rs` l.3600 | Copie `unit.float_uniforms` dans le bloc d'uniforms GPU à chaque draw → un second draw avec uniforms échangés fonctionne côté Vulkan | VÉRIFIÉ (code lu) |
| `REG_VERTEX_COUNT` (0x228) | `registers.rs` | Nombre de sommets du draw : signature du maillage | VÉRIFIÉ (code lu) |
| `ghost::*` (nouveau) | `zakuro-gpu/src/ghost.rs` ← `tools/blueorb/src/zakuro_ghost.rs` | `on_draw` capture la pose du joueur local, renvoie la banque d'uniforms du fantôme | à vérifier en jeu |

## Jeu (ORAS, via mémoire émulée)
| Nom donné | Adresse / forme | Rôle | Preuve |
|---|---|---|---|
| uniforms joueur r25..r27 `.w` | VS float uniforms 25..27, composante w | Translation monde X / Y / Z du joueur (matrice 3x4, lignes) | VÉRIFIÉ par le coordinateur (NOTES.md) |
| 6 draws joueur / frame | draw calls consécutifs | Corps du protagoniste | VÉRIFIÉ par le coordinateur ; à re-mesurer |
| registres de pose (bones) | à déterminer par `dump_next` | Palette d'os + translation | À MESURER (voir section Mesures) |
| genre du joueur | à déterminer | garçon/fille | DÉDUIT (MyStatus +0x05 dans la save ; nom OT à +0x48) |

## Co-op BlueOrb
| Nom | Emplacement | Rôle |
|---|---|---|
| `world_to_camera` / `project_point` | `zakuro_coop.rs` l.2588 / 2645 | Projection monde → pixel de l'écran haut, utilisée pour ancrer le pseudo sur la tête |
| `paint_nameplate` | `zakuro_coop.rs` l.1575 | Pastille avec pseudo |
| `CoopEvent` | `zakuro-core/src/room.rs` (patché par `enhancer.rs`) | Nouveau variant `GhostPose` ajouté EN FIN d'enum |

## Mesures (jeu en marche, Slateport zone 14, save de test « Nina », rasterizer matériel Vulkan)
| Fait | Preuve |
|---|---|
| 5 draw calls joueur par frame (pas 6), signatures (sommets/texture) : 816/0x200020, 660/0x80008, 780/0x80008, 372/0x1000080, 168/0x80008 | VÉRIFIÉ (dump `exp 1`) |
| r25..r27 = matrice modèle (rotation + translation monde dans .w), position = présence coop exacte | VÉRIFIÉ |
| Les registres de pose sont r25..r71 : 25-27 matrice racine, 28-31 + 62-63 os animés (seuls à changer en marchant), 32-55 et 64-71 tables de skinning par partie. Sans 32-55/64-71 le maillage est étiré entre les deux positions | VÉRIFIÉ par bissection visuelle de masques de registres (captures `shot`) |
| r3-5 / r90-92 = matrice de vue ; r86-89 = projection (clip.x = vertical, clip.y = horizontal, écran 3DS tourné) ; r76-81 = éclairage/ombre dépendant de l'environnement, à garder LOCAL | VÉRIFIÉ (calcul = position écran du joueur) |
| Genre : objet `savedata::MyStatus` (vptr 0x5E0AE4, trouvé par scan du tas 0x08000000-0x08E00000) octet +0xD : 0 garçon, 1 fille. Nina → 1 | VÉRIFIÉ live (status `gender=Some(1)`) ; valeur 0 garçon DÉDUITE de la doc (aucune save masculine testée) |
| Ghost = second `raster::draw` en `Pass::Real` avec uniforms échangés (`swap_uniforms`), marche en matériel (Vulkan) | VÉRIFIÉ (captures) ; chemin logiciel : même code `raster::draw`, NON testé |
| Marche : poses interpolées entre deux paquets (~20 Hz), jambes/bras animés visibles quand le distant marche | VÉRIFIÉ (montage de captures) |

## Taille réelle du modèle joueur (mesurée, registres GPU des 5 draws, May « Nina »)
Registres : 0x228 = nombre d'indices/sommets, 0x205 bits 16-23 = stride d'un sommet en octets, 0x227 = tableau d'indices (bit 31 = 16 bits), 0x200/0x203 = base + offset du tableau de sommets, 0x82 = dimensions texture (hauteur<<16 | largeur), 0x85 = adresse texture (×8), 0x8E = format. [VÉRIFIÉ-live (dump), interprétation des champs DÉDUITE du format PICA200]
| ord | sommets | stride | octets sommets | texture | format |
|---|---|---|---|---|---|
| 0 | 816 | 32 | ~26 Ko | 32×32 | 0xD |
| 1 | 660 | 24 | ~16 Ko | 8×8 (+2e unité 8×8) | 0x2 |
| 2 | 780 | 24 | ~19 Ko | 8×8 (+2e unité) | 0x2 |
| 3 | 372 | 36 | ~13 Ko | 128×256 | 0xD |
| 4 | 168 | 36 | ~6 Ko | 8×8 (+2e unité) | 0x2 |
Total ≈ 80 Ko de sommets + ~11 Ko d'indices 16 bits + ~35-40 Ko de textures ≈ 130 Ko bruts par modèle (donc de l'ordre de 60-100 Ko compressé) : le transfert du maillage est RAISONNABLE en taille. Ce qui n'est PAS fait : voir le rapport (rejeu avec mémoire superposée, registres de draw distants, 2e unité de texture, etc.).

## Transfert de maillage (genre/tenue différents) — VÉRIFIÉ en jeu, Slateport zone 14, fille ↔ garçon

Fichiers : `zakuro_ghost.rs` (SDK `zakuro-gpu/src/ghost.rs`), `zakuro_ghost_mesh.rs` (ajouté à `raster.rs`, module `ghost_mesh`), `zakuro_ghost_hook.rs.txt` (hook dans `Gpu::draw`), `zakuro_coop_ghost.rs` (SDK `coop_ghost.rs`).

| Élément | Rôle | Preuve |
|---|---|---|
| signature d'un draw | `signature(regs) ^ vertex_hash` (hash des 8 premiers sommets de chaque tableau). Sans le hash, fille et garçon avaient les mêmes signatures sur 5 draws sur 11. | VÉRIFIÉ (dump `GHOSTBANK`) |
| un maillage = un draw | transféré **par signature** (`GhostMeshReq{id=sig}` / `GhostMeshChunk`, 16 Ko, 25 ms entre chunks). Le jeu de draws change (repos 11, course 9, fille 12–16) donc un id global par pose ne marche pas. | VÉRIFIÉ (course) |
| adresses factices | `0x1A000000..0x1B000000`, 1 Mo par draw ; `Overlay<M: GpuMemory>` sert ces octets, le reste va à la vraie mémoire | VÉRIFIÉ (soft + Vulkan) |
| registres pris au draw distant | `REMOTE_RANGES` : 0x80..A0 (textures), 0xC0..108 (TEV), 0x140..150 + 0x1C0..1D8 (éclairage par matériau : sans eux cheveux/chapeau de May sombres chez le garçon), 0x200..238 (attributs), 0x2B0..2BD (entrées VS) | VÉRIFIÉ |
| programme du vertex shader | transféré avec chaque draw (`ShaderBits`), rejoué sur une `ShaderUnit` à nous (`with_shader`) | VÉRIFIÉ |
| uniformes de pose | lignes 6..81 prises LIVE du distant, sauf : 11..13 (matrice dépendant de la caméra : remplacée par celle d'un de nos draws si la ligne distante n'est pas l'identité) et 76..78 (soit une matrice d'os proche de la racine = distant, soit notre éclairage = local : test `near_root`, < 45 unités de la racine r25..27) | VÉRIFIÉ (course : plus d'épine) |
| « épine » (B1) | un sommet lié à une matrice d'os non copiée part vers l'origine/une ancienne position. Cause finale : lignes 76..78 (os du draw de 1500 sommets en course) | bissecté avec `GHOST_SKIP_VERTS`, corrigé |
| draws de course | les pièces penchées ont une racine à jusqu'à ~17 unités du joueur : acceptées jusqu'à 22 (`RUN_SLACK`) une fois qu'un draw strict (6) a ouvert la frame | VÉRIFIÉ (dump `GHOSTNEAR`) |
| ombre (B2) | c'est le draw de 6 sommets : rejoué comme les autres, posé au sol du distant | VÉRIFIÉ |
| choix du draw local d'accroche | le draw étranger j part après notre draw `min(j, dernier)` ; si `s.last[j].sig == sig` on fait le Classic (notre maillage, sa pose) | VÉRIFIÉ |

Outils de debug restants (inoffensifs) : `exp 1` (dump `GHOSTBANK`/`GHOSTFBANK`/`GHOSTNEAR`), env `GHOST_SKIP_VERTS=n,m`, logs `GHOSTWANT`, `GHOSTCAPTURE failed`.

Limites connues : vélo, surf, tenues non mesurés ; un seul partenaire à la fois ; compression absente (≈130 Ko par modèle, ~0,3 s).
