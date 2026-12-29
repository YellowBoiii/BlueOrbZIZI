# WARPGUARD — contrôle d'accès des téléportations co-op

Code : `tools/blueorb/src/zakuro_coop_access.rs` (SDK : `coop_access.rs`). API unique (méthode de `CoopRuntime`) :
`can_warp_to(&mut self, system: &mut System, zone: u16, pos: [f32; 3]) -> Result<(), Raison>` ; `raison.to_string()` = phrase française.
Pour l'interface (sans `System`) : `warp_refusal(&mac) -> Option<Raison>`, verdict rafraîchi environ une fois par seconde.
La fonction ne vérifie pas que le jeu est au repos (menu, combat) : cela reste `warp::may_inject`.

## Mémoire (exe, ROSA EUR v1.4)
| Quoi | Où | Preuve |
|---|---|---|
| SaveData | `*(*(GM+0x1C))` | live |
| `EventWork` | SaveData+0x13140 (vptr 0x5DF40C) | live + statique |
| drapeaux d'événement | EventWork+0x2F4, bit n, n < 0xD00 (sauvegarde : 0x14A00+0x2F0) | statique (0x12FD48 lit, 0x406B30 met, 0x11FA10 efface) |
| Misc / badges | SaveData+0x3418 (vptr 0x5E0944), octet +0x14 (sauvegarde 0x4200+0xC) | live |
| MyStatus / TID+SID | SaveData+0x129A0, +8 | live |
| table « zone visitée » | exe 0x5862E0, 78 × {drapeau, kind, -, -, zone} u16 ; bit 1 de kind = mis à l'arrivée | statique |
| 2e table de drapeaux d'arrivée | exe 0x5865EC, 42 × {zone, 4 drapeaux}, filtrée par 0x586790 | statique |

Les deux tables sont appliquées par 0x3D402C, appelée par « applique la Location » (0x3D5CFC) : **une téléportation met donc aussi
le drapeau de la zone d'arrivée**, comme une arrivée à pied.

## ROM (RomFS)
- `a/0/1/3` : 536 zones, puis (entrée 536) les en-têtes de 0x38 o : +4 matrice, +0x1A zone extérieure parente, +0x1C & 0x1FF nom de lieu (`a/0/7/4`, fichier 90 en français).
- zone (LZ11, conteneur « ZO »), section 1 : 12 o d'en-tête (compteurs +4 meubles 0x14 o, +5 PNJ 0x30 o, +6 portes 0x18 o). PNJ : +0xA script, +0x28/+0x2A tuile. Porte : +0 zone, +2 porte d'arrivée, +8/+0xC centre x/z (unités monde), +0xE/+0x10 taille en tuiles.
- scripts d'obstacles : 10050 rocher à casser, 10052 arbre à couper, 10054 rocher à pousser ; 10400 = Centre Pokémon, 10095/10117 = boutique. [DÉDUIT de leur répartition par zone]
- `a/0/4/0` matrice (« MM » : +4 l, +6 h, u16 blocs) ; `a/0/3/9` blocs de 40×40 tuiles u32 : bit 0 = infranchissable, bit 1 = eau. Tuile = monde / 18.

## Décision
1. Départ : refusé depuis Ligue, Maison de Combat, base secrète, sous l'eau, scène, ou en surf (tuile d'eau).
2. Histoire : liste toujours refusée ; sinon drapeau d'arrivée du jeu. Routes et villes de surface aussi ouvertes avec 8 badges ; Éternara, Ligue, grottes : drapeau obligatoire. Arène : son badge. Tronçon sans drapeau : drapeau du lieu situé derrière. Intérieur ou étage : lieu parent connu ET (Centre/boutique, OU déjà parcouru, OU 8 badges).
3. Arrivée : tuile sèche (ou porte), puis parcours à pied sans CS jusqu'à un Centre/boutique, un autre lieu extérieur connu, ou la position actuelle du joueur. Les rebords sont comptés comme des murs.

Historique : `<données>/coop_zones/<TID+SID>.txt`, zones où le joueur est resté 3 s. Il ne remplace jamais le drapeau du lieu parent.
