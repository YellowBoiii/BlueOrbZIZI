# 03 — Objets du terrain : `MoveModel`, PNJ, joueur, genre

## 1. Le tableau de MoveModel

- Classe `field::mmodel::MoveModel` (vtable **0x005DF370**, 2 slots virtuels = destructeurs ; base `field::mmodel::MoveModelBase` vtable 0x005DF360 ; qui dérive de `proj::motion::TerrainInterface`).
  [VÉRIFIÉ statique: RTTI ; VÉRIFIÉ live: 32 objets du tas ont `*(u32*)obj == 0x5DF370`]
- **32 objets contigus, pas 0xAB0** (= taille de la classe). Base du tableau = `*(u32*)( *(u32*)(DM+0x20) + 0x369C )` où `DM = *(GM+0x1C)`. Dans mon run : 0x08D1E9A8,
  0x08D1F458 (= +0xAB0), … 0x08D334F8 ; **l'adresse du tableau ne change pas entre la zone 265 et la zone 14**. [VÉRIFIÉ live: `find32 5DF370 8000000 8DF0000` → 32 adresses ;
  `DM+0x20`=0x08D1AD4C, mot à +0x369C = 0x08D1E9A8]
- Un slot est **vivant** si `u32@+4 & 1` (flags). Slots vides : tout à zéro sauf le vptr. [VÉRIFIÉ live]
- **L'index du joueur n'est pas fixe** : slot 3 en zone 265 (Centre Pokémon, 3 PNJ présents : indices 0..2), slot 11 en zone 14 (11 PNJ). Les PNJ occupent les premiers slots, le joueur est placé après. Le joueur se
  reconnaît à `u16@+0x0C == 0x00FF`. [VÉRIFIÉ live]
- Constructeur `MoveModel::MoveModel` = **0x0011F8C0** (ARM) : appelle le constructeur de base **0x0012C430**, pose le vptr 0x5DF370 (le vptr de base 0x5DF360 est posé avant), initialise 4 sous-objets de 0x1B4 octets à +0x154 (via le
  helper de construction de tableaux 0x0010018C), puis des champs aux offsets 0x8B4…0xA98. Destructeur : 0x003F4558. [VÉRIFIÉ statique: désassemblage]
  Ces fonctions sont dans l'**exe**, pas dans DllField : les méthodes de MoveModel se trouvent dans l'exe (la plage 0x11F8C0–0x12C… et autour).

## 2. Champs (offset → rôle), preuve

Légende : **S** = valeur constante pendant la partie, **E** = état qui varie. Relevés : 4 PNJ du Centre + 12 de la ville (snapshots) et 7 instants du joueur
(idle bas, marche droite milieu/fin, idle droite, marche haut, idle haut, course droite). [VÉRIFIÉ live]

| Offset | Type | Rôle | Preuve / valeurs |
|---|---|---|---|
| +0x00 | u32 | vptr = 0x5DF370 | S |
| +0x04 | u32 | **flags** : bit0 = slot vivant ; PNJ : 0x08010003 ; joueur : 0x02010443 (Centre) / 0x00010443 (ville) | E (bit 0x02000000 du joueur change entre Centre et ville) |
| +0x08 | u32 | flags 2 : PNJ 0x00004006, joueur au repos 0x20004002 → marche 0x20004402 | E |
| **+0x0C** | u16 | **ID local de l'objet dans la zone** (PNJ 1,2,6,7,0xD,0x10…) ; **0x00FF = joueur** | [VÉRIFIÉ live] |
| **+0x0E** | u16 | **ID de la zone de l'objet** (265 = 0x109 au Centre, 14 = 0x0E en ville) — *pas* un « obj code » | [VÉRIFIÉ live: change avec la zone] |
| **+0x10** | u16 | **ID de modèle / ressource personnage** (PNJ : 0xE8, 0x12A, 0xDE, 0x120, 0x11C, 0xF7…; joueur féminin : **0xAB**) — *pas* un « move code » | [VÉRIFIÉ live: valeurs répétées pour des PNJ identiques; le joueur a une valeur propre]. Nom précis du champ : [DÉDUIT] |
| +0x12 | u16 | 1 pour le joueur ; 0 PNJ | S |
| +0x18 | u32 | PNJ : 0x00010001, 0x00030002… (variante/anim init) | [INCONNU] |
| **+0x1C/+0x20/+0x24** | f32×3 | **vecteur de direction (unitaire)** : bas = (0,0,1), droite = (1,0,0), haut = (0,0,−1), gauche = (−1,0,0) | E [VÉRIFIÉ live]. Yaw = atan2(x, z). |
| +0x28/+0x2C/+0x30 | f32×3 | 2ᵉ vecteur unitaire (identique au précédent à l'arrêt, suit en marche) | E. **Norme ≈ 1 en toute circonstance → ce n'est pas une vitesse.** |
| +0x34…+0x48 | f32×6 | deux autres vecteurs (lissage/orientation précédente) | E |
| +0x58 | u32 | état de mouvement/anim : idle 0x1600, marche haut 0x1610, course 0x1619 | E [INCONNU: signification des bits] |
| **+0x94/+0x98/+0x9C** | f32×3 | **position en TUILES** (coordonnées de grille) : x = ⌊monde/18⌋, ex. 19.0, 21.0, 23.0 ; z = 32.0, 31.0 | E [VÉRIFIÉ live] |
| **+0xC0/+0xC4/+0xC8** | f32×3 | copie de la précédente (cible/suivante) | E |
| **+0xEC/+0xF0/+0xF4** | f32×3 | **position monde** (x, y=hauteur, z) ; au repos au centre de la tuile : x = 18·tuile + 9 (p. ex. 423 = 23,5·18) | E [VÉRIFIÉ live] |
| **+0x114/+0x118/+0x11C** | f32×3 | **position de dessin** (= monde, peut s'en écarter quelques frames) | E [VÉRIFIÉ live] |
| +0x148…+0x190 | | copies de position/heading (valeurs d'init des PNJ ; 0 pour le joueur) | [INCONNU] |
| +0x300/+0x304 | | PNJ seulement : 0x00010001 / 1 | [INCONNU] |
| +0x824 | u32 | état animation (0x16, 0x17, 0x1A, 0x1B, 0x1D, 5) : change avec l'action (idle/marche/course) | E [INCONNU: table] |
| +0x830 | f32 | 12.0 (idle), 7.0 / 8.0 (marche) / 8.0 (course) | E [INCONNU: signification — durée/frame ?] |
| +0x834/+0x864/+0x86C/+0x920/+0x924 | f32 | valeurs de vitesse/inertie (4,5 en course, ±2,5714 = 18/7 en marche) | E [DÉDUIT: vitesse de déplacement par axe, ±18/7 en marche] |
| +0x904/+0x908/+0x90C | u32 | commande d'action courante (0x45, 0xFE, 0xFF, …) | E [INCONNU] |
| +0x974 | u32 | 0x0001 idle, 0x1001 marche, 0x1901 course | E [DÉDUIT: drapeaux d'allure] |
| +0xA20…+0xA6C | | blocs de lissage (valeurs ~1.5, 5.2 qui varient) | E [INCONNU] |
| +0xAB0 | | fin de l'objet | S |

Ce que contient la ctor (valeurs initiales) : +0x04/+0x08 = 0, +0x0C…+0x1A = 0 (u16), vecteurs initialisés avec les trois composantes égales à une même constante flottante (`vldr s16`), un mot lu à 0x5A565C est copié dans +0x8A8/+0x8AC/+0x8B0, +0x8B4/+0x8B8/+0x8BC = 0, octets +0x9A0…+0x9A2 = 0xFF,
+0x9A4/+0x9A6 = 0xFFFF, +0x9F6 = 3, +0xA2C = 1, 4 sous-objets de 0x20 octets à +0xA30 (valeurs 4, 5, 2, 3 aux octets +0xA34/+0xA54/+0xA74/+0xA94). [VÉRIFIÉ statique: ctor 0x11F8C0 / 0x12C430]

### Conséquences pour le code coop existant

- `check_candidate_player_model` (`id@+0x0C == 0xFF`, flags bit0) **correct**. [VÉRIFIÉ live]
- `scan_models_array` : `obj_code = u16@+0x0E` est **l'ID de zone**, le test `(1..=260).contains(&obj_code)` **exclut tous les PNJ des zones > 260** (le Centre Pokémon = 265, d'où `VM:ok(1)` : seul le joueur est vu). En zone 14, 11 PNJ passent. [VÉRIFIÉ live]
- `move_code = u16@+0x10` est en fait l'ID de modèle : la « détection de PNJ avec IA » (`move_code != 0`) ne distingue rien, et `hijack` qui écrit `+0x10 = 0` **change le modèle** du PNJ détourné (effet visuel/crash possible). [DÉDUIT de la sémantique vérifiée ; effet réel d'écrire 0 : non testé]
- `speed = hypot(+0x28, +0x30)` vaut toujours ≈1 : à remplacer (p. ex. variation de position entre deux échantillons, ou `+0x974`). [VÉRIFIÉ live]
- Les 4 copies de position (`+0x94/+0xC0` = tuiles, `+0xEC` = monde, `+0x114` = dessin) : le code coop traite les 4 comme des « positions monde » dans `set_model_all_positions`, ce qui écrit des coordonnées **monde** dans les champs **tuile** : cela fausse la grille de collision des PNJ détournés. [VÉRIFIÉ live pour la nature des champs ; effet de l'écriture : DÉDUIT]

## 3. Alternative sans MoveModel pour la présence du joueur : `PlayerWork`

`DataManager` embarque un `field::PlayerWork` (vptr **0x005DEBD0**) à `DM+0x120`. [VÉRIFIÉ live: valeurs lues pendant que je marche]

| Offset (depuis DM) | Rôle |
|---|---|
| +0x50 / +0x54 / +0x58 | position monde du joueur (x, y, z) — suit le joueur à l'unité près |
| +0x134 / +0x138 / +0x13C | 2ᵉ copie de la position (`PlayerWork+0x14`) |
| +0x120 | vptr PlayerWork |
| +0x124 (u16) | **zone courante** |
| +0x126 (u16) | **direction** : 0 haut, 1 bas, 2 gauche, 3 droite |
| +0x44/+0x46 | copie de l'état direction (u16@+0x46 : 1/3/0/2 aux mêmes instants) |
| +0x88/+0x90 | autre position mémorisée (333, 2, 441 dans mon run : dernier point d'entrée ?) [INCONNU] |

Conséquence : la présence (zone, position, direction) peut s'échantillonner **sans scanner 32 MoveModel**, de façon stable à l'intérieur comme à l'extérieur.

## 4. Création des PNJ et ressource qui définit leur modèle

- Les PNJ d'une zone viennent des données de zone (fichier GARC « zone data / NPC » du RomFS) : entrée NPC = (ID local, modèle, code de mouvement…). [PUBLIC: PKHeX/pk3DS « ORAS Zone Data », Project Pokémon research] — le champ `+0x10` de l'objet est ce « modèle » (valeurs 0xE8, 0x12A… cohérentes avec une table de modèles).
- Les `field::script::*Object` (Pawn) pilotent le comportement : `RegularObject`, `InteractiveObject` (PNJ parlants), `AIObject` (patrouille/IA), `InitObject`. [VÉRIFIÉ statique: RTTI] Lien exact objet-script ↔ MoveModel : [INCONNU].
- Les codes de mouvement (`field::mmodel::MoveCode*` : p. ex. `MoveCodeTrainerPair`, `MoveCodeSecretBaseTrainer`) sont des classes de **DllField** (vtables 0x10..., liste dans `classes.csv`, filtre `field::mmodel::MoveCode`). Comment un MoveModel est lié à son MoveCode : [INCONNU] (probablement un pointeur sous-objet ; voir le ctor des `MoveCode*`).
- Actions/animations : classes `field::mmodel::ActionCmd*` (DllField) — p. ex. `ActionCmdDirRotateBackForCameraBehind`. [VÉRIFIÉ statique: RTTI]
- Dessin : `field::mmodel::DrawCodeHero` (DllField, vtable offset 0x107c84, 9 slots) pour le héros. [VÉRIFIÉ statique]

## 5. Joueur : May / Brendan, tenues, genre

- Genre : `MyStatus+5` (0 = garçon/Brendan, 1 = fille/May). Save de test : 1. [PUBLIC PKHeX + VÉRIFIÉ live et save]
- Le modèle est choisi par **classe** : `xy_system::dress_up::DressUpIHero` (garçon, vtable 0x5e1600, 39 slots) / `DressUpIHeroine` (fille, vtable 0x5e1750) avec leurs variantes
  `DressUpFieldHeroCore` / `DressUpFieldHeroineCore`, `DressUpBattleHero(ine)`, et gestionnaires `DressUpManager` (vtable 0x5e1740, deux instances vivantes à 0x082A7E4C et 0x082AA1BC dans mon run),
  `DressUpDataCacheManager` (0x5E1A3C, 0x08B8E478), `DressUpResourceManager` (0x5E1A2C). `app::kisekae::Manager` (vtable 0x5DD2D0, objet 0x08D38A68 = `DM+0x34`) gère l'habillage (kisekae = « changement de tenue »).
  [VÉRIFIÉ statique pour les classes/vtables ; VÉRIFIÉ live pour les instances de Manager]
- Aucune instance de `DressUpIHero(ine)`/`FieldHeroCore` n'a été trouvée dans le tas (par vptr) pendant la marche en ville → le modèle de terrain n'est pas un objet de ces classes à cet instant, ou il est tenu par une autre
  représentation. Lien exact genre → ressource modèle : [INCONNU]. Piste fiable : les ID de modèle (`+0x10`) du joueur (0xAB pour la fille) ; comparer avec une save garçon pour obtenir l'ID masculin. [INCONNU: pas de save garçon testée]
- Les animations jouées par le joueur sont dans le MoveModel (`+0x824`, `+0x830`, `+0x904`) mais l'ID d'animation « marche/course/idle » n'a pas été décodé (voir tableau).
