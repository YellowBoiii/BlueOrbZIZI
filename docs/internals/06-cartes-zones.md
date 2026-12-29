# 06 — Cartes, zones, warps

## 1. Zones observées [VÉRIFIÉ live]

| ID de zone | Lieu | Comment obtenu |
|---|---|---|
| **265** (0x109) | Centre Pokémon de Poivressel (Slateport), intérieur | position de départ de la save de test ; `DM+0x124` = 265, `MapManager+0xF0` = 265 ; module de scène chargé : `DllUSPokecen` à 0x00838000 |
| **14** (0x0E) | Poivressel (Slateport City), extérieur | sortie du Centre ; coordonnées d'entrée ≈ (459, 20, 459), porte du Centre ≈ (426, 20, 460) |

Les autres ID ne sont **pas** établis (aucun warp fonctionnel, voir §3). Listes publiques d'index de zone ORAS : [PUBLIC: pk3DS « Zone Data » / PKHeX « ORAS Locations » (`Locations.cs`)]. Attention : ces
listes publiques distinguent *index de zone* (fichier de zone dans le GARC) et *ID de lieu/Met location* (nom affiché) ; je n'ai pas vérifié que la numérotation en mémoire (`DM+0x124`) est celle du GARC pk3DS (265 et 14 sont
cohérents avec « Slateport Pokémon Center » / « Slateport City » mais je ne l'ai pas confronté à la table). [INCONNU: correspondance complète]

Bornes utilisées par le coop : `(1..536).contains(zone)` pour accepter une zone, `1..2048` dans `validate_gm_slot`. Le nombre réel de zones d'ORAS : [INCONNU] (ne pas coder en dur).

## 2. Comment le jeu charge une carte

- Le **MapManager change à chaque chargement** : `GM+0x48` valait 0x08248DD4 (zone 265) puis 0x0824B144 (zone 14). Le pointeur doit être relu à chaque frame (le coop le fait via `validate_gm_slot_mode`). [VÉRIFIÉ live]
- `MapManager+0xF0` (u32) = zone courante ; `MapManager+0xF8` (u32) vaut 0xFFFF au repos ; `+0xFC` = 0 ; `MapManager+0x100` = pointeur renderer. [VÉRIFIÉ live]
- Les changements de carte sont des **événements** (`field::EventMapChange*`, classes `gamesystem::GameEvent`) : `Default` (porte/entrée normale, vtable 0x5DF19C, ctor 0x003D655C), `Teleport` (0x5DF204, dérivé de Default), `Anawohoru` (Tunnel/Creuse, 0x5DF270),
  `Ananukenohimo` (Corde sortie, 0x5DF2F8), `Core` (0x5DF0FC), `Fake` (0x5DF11C), `GameOver` (retour au Centre après défaite, 0x5DF1E4), `AndDemoCall` (0x5DF2B8). Le ctor `EventMapChangeDefault` (0x3D655C) lit `this+0x1C` (pointeur vers le GameManager, champ de la classe de base `GameEvent`), manipule des sous-objets situés à `*(GM)+0x3400` et `*(GM)+0x20400` (dans le premier tas) et appelle les helpers 0x3CA9C0, 0x3CBD50, 0x3CBDEC, 0x1E7A68, 0x1E7A2C ; son dernier argument de pile (`sp+0xA4`) est un descripteur de destination. [VÉRIFIÉ statique: désassemblage ; interprétation DÉDUITE]
- Chaque zone « scène » charge un module `DllUS…` : `DllUSPokecen` (Centre Pokémon), `DllUSGymElec/Esper/Fighting/Fire/Flight/Water` (arènes), `DllUSMirror`, `DllUSPassage`, `DllUSR113`, `DllUSAreaBridge/FriendShip/Tenji/WaterSurface`,
  `DllUSBigFourDragon`, `DllUSContestMuseum/Venue`, `DllUSSecretBase`, `DllUSShrine`. Les classes sont des `field::FieldUniqueSequence*`. [VÉRIFIÉ statique: RomFS ; VÉRIFIÉ live pour DllUSPokecen]
- Entrées/portes : module `DllFieldEventEntranceIn`; événement `EventMapChangeDefault`. Table des warps (zone → zone, position d'arrivée) : dans les **données de zone** du RomFS (fichiers GARC), format [PUBLIC: pk3DS / Project Pokémon « Zone Data ORAS » : entrées « Warp »/« Entrance »]. Non extraites ici. [INCONNU]

## 3. Warp par écriture mémoire : **ne fonctionne pas** [VÉRIFIÉ live]

Protocole : instance dans la ville (zone 14) puis dans le Centre (zone 265) ; `wr <MM+0xF8> <zone:u32 LE><0:u32>` pour zone ∈ {14, 15, 17}. Résultat : la valeur est lue puis **remise à 0xFFFF dès la frame suivante**
(le `wait 1` suivant montre 0xFFFF) mais **ni la zone (`DM+0x124`) ni la position ne changent** pendant 240 frames. Reproduire : `py -I - <<EOF … g.warp(15) … EOF` (voir `tools/README.md`, `g.py`).
Hypothèses : (a) `+0xF8` est une *file* consommée par un système qui exige un état particulier (l'événement `EventMapChange*` doit être en cours) ; (b) la zone cible n'a pas de données de départ ; (c) le champ n'est pas la requête. [INCONNU laquelle]

Conséquence pour le coop : `trigger_map_warp` (écriture `+0xF8`) ne déclenche pas de changement de carte ; la téléportation « suivre le Chef » ne marche que si le Chef et l'invité sont déjà dans la même zone (téléportation de coordonnées).
Chemin recommandé à étudier : construire/lancer un `field::EventMapChangeTeleport`/`Default` via le GameManager (ctor 0x3D655C, paramètres à décoder), ou rejouer l'entrée d'une porte.

## 4. Exploration automatique de Poivressel (pour mémoire)

Position de tuiles = monde/18. Limite nord observée : z = 63 (clôture), le passage vers la Route 110 n'a pas été trouvé. Zones traversées pendant l'exploration : uniquement 14 et 265.
