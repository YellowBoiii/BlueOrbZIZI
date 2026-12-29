# Combats partagés : offsets (Omega Ruby)

Code : `tools/blueorb/src/zakuro_coop_battle.rs`, `zakuro_coop_wild2.rs`. Liaison : `pvp-functions.md`.

## Événement de combat (`ev`)
| Offset | Sens |
|---|---|
| +0x29 | 1 = l'événement gère lui-même la défaite (posé sur tout combat forcé, sinon le jeu de l'invité se ferme) |
| +0x30 | BATTLE_SETUP (`S`) |
| +0x148 | argent gagné (`S+0x118`) |
| +0x14C | résultat : 0 défaite, 1 victoire, 3 fuite, 5 capture, 6 erreur de liaison |
| +0x14D | emplacement capturé |

Mode « 2 humains contre 2 IA » : `S+0x48=1`, `S+0x49=2` ; position hôte 0, invité 2.
Un résultat 6 laisse un écran noir définitif : il est remplacé par 3 avant le retour au terrain.

## Module de combat (`0x081FB500`)
| Offset | Sens |
|---|---|
| +0x10 | setup |
| +0x88 | équipes telles que le joueur les voit (toujours justes) |
| +0x428 | équipes en avance ; chez l'invité, figées au premier gain d'expérience |
| +0x815 | position du joueur |

Équipes à partir de +4, pas 0x1C : 6 pointeurs, nombre à +0x18.
Pokémon de combat : +0 source, +0x0E PV max, +0x10 PV, +0x116+14*i capacité/PP.

Le moteur ne recopie l'équipe en sauvegarde que chez l'hôte ; pour l'invité, PV et PP sont pris dans +0x88 et écrits avant EventBattleReturn.

## Drapeau de dresseur
`0x6CC + numéro`. Une revanche PokéNav (ex. Calvin 198) ne dépend pas de ce drapeau : tester avec un dresseur ordinaire (n° 8, zone 24).
