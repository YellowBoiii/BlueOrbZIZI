# Combat entre joueurs par le salon — fonctions du jeu (Rubis Oméga EUR v1.4)

[J] = observé en jeu, [S] = lu dans le désassemblage. DllBattle est chargé en 0x006F3000 (adresse = 0x6F3000 + décalage).

## Principe [J]
Le moteur de combat a un mode communication complet : un serveur (joueur d'index 0), un client par joueur. Équipes, MyStatus,
graine aléatoire, choix et ordres passent tous par une quinzaine de fonctions `gflnet::p2p::NetGame` de l'exe, appelées à
travers des relais d'import (`ldr pc,[pc,#-4]` + adresse). On lance l'événement de combat normal avec une configuration
« communication » et on fait pointer ces relais vers une boîte aux lettres reliée au salon. Réécrire le mot d'adresse d'un
relais est pris en compte aussi par le code recompilé.

## Lancement
| adresse | rôle |
|---|---|
| 0x0012BB5C(8), 0x00123480(taille, tas) | tas, `new` |
| 0x003DB524 | constructeur `field::EventBattleCall` (0x290 octets, vtable 0x005DED9C) |
| 0x001D6AF4(S, GM, situation, règle, [pile] netgame, mode, index, tas) | remplit BATTLE_SETUP pour un combat en communication ; copie l'équipe |
| 0x003B6150(équipe, i), 0x00139C00(poké) | membre d'équipe ; `RecoverAll` (PV, statut, PP) appliqué à la COPIE |
| 0x00108CB0(EventManager = [GM+0x18], ev) | met l'événement en file |

`ev+0x20` → S, S = `ev+0x30`, `ev+0x2B` = 1 : jamais de « K.O. général ».
BATTLE_SETUP : +0 genre (3 = communication), +1 règle, +4 situation (0x28), +0x44 NetGame*, +0x48 mode, +0x4A index, +0x4C équipes[4],
+0x5C MyStatus[4], +0x11C résultat : 0 défaite, 1 victoire, 3 j'ai abandonné, 4 l'autre a abandonné [J], 2 nul [S].
`EventBattleReturn` (0x003E8904) ne recopie ni équipe, ni argent, ni exp quand le genre vaut 3 [S], sauvegarde comparée [J].

## Relais NetGame de DllBattle (décalage → fonction → remplaçant)
| relais | exe | rôle |
|---|---|---|
| 0x06C8 | 0x42C1FC | entrer en session → rien |
| 0x06E8 | 0x42C5C8 | session prête |
| 0x0780 / 0x19D0 | 0x42C48C / 0x42C43C | barrière : début / tout le monde y est (comptées, id 2 puis 4) |
| 0x0770 / 0x1A08 | 0x42CA30 / 0x42CB14 | envoi à tous (retour à soi compris) / au masque de joueurs |
| 0x0778 / 0x0798 | 0x42C88C / 0x42CB38 | réception (tout / une commande) |
| 0x1DD8 | 0x42CAA8 | nombre de joueurs → 2 |
| 0x08D8 / 0x08B0 | 0x42D040 / 0x42D0A4 | mon index / suis-je l'hôte |
| 0x06E0 / 0x06D8 | 0x12C7DC / 0x42131C | erreur réseau (non nul = abandon propre) / autre test d'erreur → 0 |
| 0x0800, 0x0890, 0x08B8 | 0x42D020, 0x42D0B4, 0x42D22C | quitter, canal non fiable → rien |

Commandes vues [J] : 1 version, 2 graine/règles (24 o), 3 équipe (1560 o), 5 MyStatus (368 o), 7 serveur→client, 8 client→serveur.

## Boîte aux lettres
Bloc privé RWX de 0xC000 octets aligné sur 64 Kio ; code en +0x100 (source : `tools/pvp_blob.py`, assemblé avec keystone),
2 cases d'envoi en +0xC00, 5 de réception en +0x3C20 (en-tête 0x10 + 0x1800). L'hôte (`coop_pvp.rs`) les vide et les
remplit à chaque frame ; transport `CoopEvent::Pvp { to, kind, id, data }`.

## Limites
Une erreur réseau n'est vue par le moteur qu'entre deux choix : un joueur resté sur le menu doit choisir une attaque pour sortir.
