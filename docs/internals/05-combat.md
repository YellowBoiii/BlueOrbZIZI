# 05 — Combat, rencontres, détection, allié

**Limite assumée** : aucun combat n'a pu être déclenché pendant cette session (la ville de Poivressel n'a pas d'herbe haute, la sortie vers la Route 110 n'a pas été trouvée par exploration automatique,
voir `06-cartes-zones.md`). Tout ce qui suit sur le déroulement *pendant* un combat est donc **[DÉDUIT]/[INCONNU]** ; l'état *au repos* et la structure statique sont vérifiés.

## 1. Ce qui est établi (statique)

- Le combat est un **module** : `DllBattle.cro` (1 089 536 o, 73 classes `btl::*`). Il est chargé à la demande par `field::EventBattleDll` / `field::event::BattleDllReadThread` (thread de lecture, vtable exe 0x5DF340,
  base `gfl::base::Thread`). [VÉRIFIÉ statique: RTTI]
- Processus principal : **`btl::BattleMainProc`** (DllBattle, vtable offset **0xE55AC**, 9 slots, base `gfl::proc::BaseProcess`, ctor DllBattle+0x340A8, dtor +0x3410C). Vue : `btl::BattleViewSystem` (vtable +0xE57BC, **102 slots**),
  paramètres : `btl::app::BattleParameterAccessor` (vtable +0xE5DF0, 19 slots), sprites dresseurs `btl::BtlvModelTrainer` (48 slots). [VÉRIFIÉ statique]
- Appel depuis le terrain : événements `field::EventBattleCall` (vtable 0x5DED9C), `EventAZBattleCall` (0x5DF07C, classe héritée de XY, rôle exact [INCONNU]), `EventRentalBattleCall` (0x5DF1C4), `EventNetworkBattleCall` (0x5DF22C),
  `EventBattleInstBattleCall` (0x5DF298, Battle Maison), `EventBattleMatch` (0x5DEE94), `EventBattleReturn` (0x5DF09C, retour de combat), `EventCaptureCall` (démo de capture Wally/…), `EventNormalLose`. Chacun dérive de `gamesystem::GameEvent`
  (6 slots : dtor ×2 + 4 fonctions de cycle). [VÉRIFIÉ statique]
- Rencontres : `savedata::Encount` (vtable 0x5E0A24 ; objet vivant 0x08C81478 dans mon run : mots à +4 = 0x4D, +8 = 0x1C5, +0x18 = 0x1C5), `field::EventEncountEffect` (DllField, vtable offset 0x107664, effet d'entrée de combat), `field::mmodel::FieldMoveModelEffectDivingEncount`,
  module `DllFieldEventContactEncount` (rencontre « contact » avec un dresseur/Pokémon visible), `app::skyTrip::BMEncount` (vol). Le tirage d'une rencontre dans l'herbe n'est pas une classe nommée : [INCONNU]. [VÉRIFIÉ statique pour les noms]
  - Les 3 mots de `Encount` n'ont pas bougé pendant 150 pas en ville : ce sont probablement des compteurs liés à l'herbe (pas depuis la dernière rencontre…) [DÉDUIT, non testé en herbe].

## 2. Constantes du code coop, état de vérification

| Constante coop | Verdict |
|---|---|
| `ORAS_BATTLE_MAIN_PROCESS = 0x08C69214` (« battle::Process ») | **Aucune classe `battle::Process` n'existe dans le RTTI** (la classe du combat est `btl::BattleMainProc`, chargée dans un module). L'adresse 0x08C69214 est dans le tas, **toute la zone 0x08C69180–0x08C69480 vaut 0** au repos (zone 265 et 14) et aucun pointeur n'y mène. [VÉRIFIÉ live: dump] Elle a donc pu être trouvée dans un autre état (en combat) ; son caractère **fixe** entre runs n'est pas prouvé (le tas est alloué dynamiquement) → à re-vérifier dès qu'un combat est lancé. [INCONNU] |
| `is_battle_active` : `cfg = *(0x08C69214+0x38)`, `*(cfg+0x4C) == team_ptr` | cohérent avec « faux au repos » (les deux mots lus valent 0) ; positif jamais observé. [INCONNU] |
| `apply_double_battle_format` : `cfg+0x00` = « contre un dresseur », `cfg+0x01` = format (0 simple → 1 double), `*(cfg+0x50)` = équipe adverse, compteur adverse à `team+0x18` | **non vérifié** ; seul `team+0x18` = compteur est vérifié pour l'équipe du joueur. [INCONNU] |

**Recommandation** : détecter le combat par la **classe de l'événement courant** (`vptr(*(EM+0))` ∈ {EventBattleCall, EventNetworkBattleCall, EventBattleInstBattleCall, EventAZBattleCall, EventRentalBattleCall, …}) — voir `02-managers-et-sauvegarde.md` §5 — et/ou par la présence de `btl::BattleMainProc` dans le tas
(`find32 <DllBattle_base + 0xE55AC>`; la base de DllBattle se lit dans zakuro.log « recompiled code for DllBattle runs at … »). Fin de combat : `EventBattleReturn` / retour de la classe `FieldmapProc`. [DÉDUIT]

## 3. Sauvage / dresseur / scripté

- Sauvage dans l'herbe : événement de combat lancé par le terrain après tirage ; dresseur : `EventContactEncount…`/script Pawn (`field::script::InteractiveObject`) puis `EventBattleCall` ; scripté (Poocheyena de départ, Wally, légendaires) : via `EventScriptCall` → commande script « battle » puis `EventBattleCall`/`EventCaptureCall`.
  [DÉDUIT: structure des classes ; non observé] Distinguer par le type d'événement et par le script en cours : [INCONNU].
- Public : règles de rencontre (taux par type de terrain, pas, repousse) [PUBLIC: Bulbapedia « Wild Pokémon generation IV–VI », Smogon « Gen 6 encounter mechanics »] — non confirmées dans ce build.

## 4. Pokémon du joueur → emplacements de combat

[INCONNU] : la liaison se fait dans `BattleMainProc` via `BattleParameterAccessor` ; l'équipe source est `PokemonParam` (le même objet que celui du §4 de `02`, un `PartyParam` dérivé) ; la copie vers
les `BTL_POKEPARAM` n'a pas été observée.

## 5. Ajouter un allié en double combat (pistes)

- Public (série) : les combats doubles « multi » du jeu (Steven avec le joueur, Maxie/Archie…, Tag Battle) utilisent un **format de combat multi** avec un partenaire IA ; ce format existe dans le jeu (classes `btl::*`, `netapp::battle_match::*`). Les combats multi réseau (`EventNetworkBattleCall`) sont le chemin le plus proche d'un allié humain. [DÉDUIT: RTTI ; PUBLIC: connaissance générale du jeu]
- Approche du coop actuel (forcer `format=double` + dupliquer la cible) : **non vérifiée** (voir §2).
- Étape recommandée : d'abord déclencher un combat sauvage sur l'instance de test (herbe de la Route 110/Route 117 par exemple), faire `find32 <BattleMainProc vtable>` et diff de la structure de paramètres avant/après, puis re-tester les offsets du §2.
