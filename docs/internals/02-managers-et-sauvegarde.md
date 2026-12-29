# 02 — Gestionnaires globaux, équipe, sauvegarde, événements

Toutes les adresses de tas ci-dessous sont celles d'**un** run (elles dépendent de l'allocateur) ; ce qui est stable est la **chaîne de pointeurs** depuis les slots globaux
(`.data/.bss`, adresses fixes). Reproduction : lancer l'instance, atteindre le Centre Pokémon de Poivressel (Slateport) [zone 265] puis la ville [zone 14], utiliser les commandes
`dump`/`find32`/`maps` du harnais (`tools/README.md`). Snapshots comparés : zone 265 vs zone 14.

## 1. Slots globaux (singletons)

Valeur lue en live à chaque slot, classe lue via `vptr` quand l'objet est polymorphe. [VÉRIFIÉ live: lecture de u32(slot) puis u32(objet)]

| Slot (.bss/.data) | Valeur (run) | Classe (vptr) | Accesseur (fonction ARM) |
|---|---|---|---|
| **0x0062F7C4** | 0x08C650B4 | **GameManager** (non polymorphe, 1er mot = `gfl::heap::CTRExpHeap*`) | `0x0014E348` (`ldr r0,=slot; ldr r0,[r0]; bx lr`) ; constructeur **0x00106ECC** (stocke `this` dans le slot) |
| 0x0062F7CC | 0x08DBEA44 | `gamesystem::ForcedReturnManager` (vptr 0x5D4594) | 0x0011EB84 |
| 0x0062F814 | 0x08C57650 | `xy_system::event::SystemEventManager` (0x5E1268) | 0x0012B94C |
| 0x0062F7E4 | 0x08D9C1B0 | `gflnet::err::ErrManager` | 0x00139660 |
| 0x0062F7E8 | 0x08C57610 | `gflnet::ndm::NdmManager` | 0x003A7D88 |
| 0x0062F7F0 | 0x08C57594 | `gflnet::nex::NexMatchMakingClient` | 0x003A7D98 |
| 0x0062F7F4 | 0x08C57714 | `gflnet::boss::BossManager` | 0x0010AB18 |
| 0x0062F7F8 | 0x08C56910 | `gflnet::wifi::WifiSystem` | 0x0012B91C |
| 0x0062F7FC | 0x08C56B64 | `gflnet::friends::FriendManager` | 0x0012B92C |
| 0x0062F804 | 0x08DBE230 | `netapp::subscription::SubscriptionManager` | 0x0012B93C |
| 0x0062F824 | 0x08C57C24 | `gfl::ro::RoManager` (charge les .cro) | 0x0012B95C |
| 0x0062F834 | 0x08C56858 | `gfl::ngc::NGWordChecker` | 0x003A7DC8 |
| 0x0063106C | 0x08C3BD54 | `gfl::ui::CTR_DeviceManager` | 0x0010E068… |
| 0x00617268 | 0x14000000 | `gfl::heap::CTRExpHeap` (tas linéaire) | 0x0010963C |
| 0x0062F808 | 0x08DBD4F0 | non polymorphe (pointeur vers struct, 12 utilisateurs) | 0x0014E358 — [INCONNU] rôle exact |

Table complète des slots avec accesseurs : `tools/slots.py` (40 slots trouvés par motif `ldr/ldr/bx`).

## 2. GameManager (0x62F7C4 → objet)

Champs lus en live (valeurs d'un run, classe via vptr du pointé quand possible) : [VÉRIFIÉ live]

| Offset | Valeur | Rôle |
|---|---|---|
| +0x00 / +0x04 / +0x08 | 0x08803000 / 0x15CC0000 / 0x08C65150 | trois `gfl::heap::CTRExpHeap` (tas) |
| +0x0C | 0x102 | [INCONNU] |
| **+0x14** | 0x08C6A180 | `gamesystem::GameProcManager` (vptr 0x5D4570) — gère le processus de jeu courant |
| **+0x18** | 0x08C6A730 | **EventManager** (voir §5) |
| **+0x1C** | 0x08C6A770 | **DataManager** (équipe, zone, modèles…) |
| +0x28 | 0x08DA46D0 | `xy_system::skybox::Skybox` |
| +0x3C | 0x08DBE6D0 | `netapp::pss::PssPacketEventList` |
| +0x40 | 0x08DBE5F0 | `netapp::assist_power::AssistPowerManager` |
| +0x44 | 0x08DBE230 | `netapp::subscription::SubscriptionManager` (le même objet que le singleton 0x62F804) |
| **+0x48** | 0x08248DD4 (zone 265) / 0x0824B144 (zone 14) | **MapManager** — **le pointeur change à chaque chargement de carte** |
| +0x58 | 0x08DBE8B8 | `field::subscreen::pss::interfare_guide::InterfareGuideManager` |
| +0x5C / +0x6C.. | | [INCONNU] |

Constructeur 0x00106ECC : `GameManager(this, heapA, heapB)`: stocke les deux premiers arguments dans +0 et +4, `+0xC = 2`, `+0x68 = 0`,
`+8 = alloc(heapA, type 7, 0x5000)`. [VÉRIFIÉ statique: désassemblage 0x106ECC]

## 3. DataManager (GM+0x1C)

| Offset | Rôle | Preuve |
|---|---|---|
| **+0x14** | pointeur vers l'objet **équipe** (voir §4) | [VÉRIFIÉ live] |
| **+0x20** | pointeur vers le gestionnaire de modèles (contient le tableau MoveModel, voir `03-objets-champ.md`) | [VÉRIFIÉ live: `*(DM+0x20)+0x369C` = base du tableau] |
| **+0x124** | u16 = **ID de zone courante** (265 puis 14) | [VÉRIFIÉ live] |

## 4. Équipe et Pokémon (PK6)

- `team` = `*(DM+0x14)` : tableau de **pointeurs** `team[i]` (i < 6) vers des `pml::pokepara::PokemonParam` (vptr **0x005DE6AC**, classe `PokemonParam` dérivée de `CoreParam`), **compteur d'équipe = octet à `team+0x18`**
  (valeur 2 dans la save de test). Les objets `PokemonParam` ont un pas réel de **0x1E4** octets dans le tas (0x8CF723C, 0x8CF7420, …). [VÉRIFIÉ live]
- `PokemonParam+4` → bloc « core » (232 o, format PK6 **chiffré** : les 4 premiers octets sont la constante de chiffrement) ; `PokemonParam+8` → bloc « stats de combat » 28 o,
  chiffré aussi. [VÉRIFIÉ live: pointeurs dans le tas, contenu chiffré; le déchiffrement est celui de `pk6.rs`] Format PK6 / ordre des blocs / clé : [PUBLIC: PKHeX `PokeCrypto`, Project Pokémon « Pokémon X/Y save »].
- Dans le fichier de sauvegarde, l'équipe est à 0x14200 [PUBLIC: PKHeX `SAV6AO.Party = 0x14200`].
- Ce que fait le runtime coop : `read_party_summary` lit `team[i]` → `param+4`/`param+8` et déchiffre ; niveau/PV viennent du PK6 (le fallback `param+8 → +4/+8/+0xA` du code est
  **non vérifié**). [DÉDUIT: lecture du code coop]

## 5. EventManager (GM+0x18) — **clé pour détecter cutscenes, menus, combats, changements de carte**

[VÉRIFIÉ live : EM = 0x8C6A730]

| Offset | Valeur idle | Valeur quand le menu X est ouvert | Sens |
|---|---|---|---|
| +0x00 | 0 | **0x08803BA4** | pointeur vers l'**événement courant** (`gamesystem::GameEvent`) ; **son vptr donne la classe** : 0x5DED7C = `field::EventSubScreen::EventFieldMenu` |
| +0x04 | 0x08C650B4 | idem | = GameManager |
| +0x08 | 0 | 0 | événement en attente (« pending ») [DÉDUIT par le code coop, jamais vu non nul] |
| +0x0C | 0 | 1 | indicateur « événement actif » [DÉDUIT] |

Conséquences : (a) le `is_event_or_cutscene_active` du coop est vrai **aussi pour le menu pause**, pas seulement pour les cutscènes ;
(b) en lisant `vptr(*(EM))` on obtient la **classe d'événement** : bien plus riche (voir la liste ci-dessous).

Classes `gamesystem::GameEvent` (vtables dans l'exe, base `gamesystem::GameEvent` vtable 0x5D45D0, 6 slots) — extrait, liste complète dans `symbols/classes.csv` : [VÉRIFIÉ statique]
`field::EventBattleCall` (vtable 0x5DED9C), `EventAZBattleCall` (0x5DF07C), `EventBattleDll` (0x5DECB4), `EventBattleMatch` (0x5DEE94), `EventBattleReturn` (0x5DF09C), `EventNetworkBattleCall` (0x5DF22C),
`EventRentalBattleCall` (0x5DF1C4), `EventBattleInstBattleCall` (0x5DF298), `EventCaptureCall`, `EventContestCall`, `EventMapChangeDefault` (0x5DF19C), `EventMapChangeTeleport` (0x5DF204), `EventMapChangeCore` (0x5DF0FC),
`EventMapChangeFake` (0x5DF11C), `EventMapChangeGameOver` (0x5DF1E4), `EventMapChangeAnawohoru` (0x5DF270), `EventMapChangeAnanukenohimo` (0x5DF2F8), `EventScriptCall`, `EventProcessCall`,
`EventFieldOpen`, `EventFieldClose`, `EventGameStart(::EventFirst/::EventContinue)`, `EventGameClear`, `EventNormalLose`, `EventSorawotobu` / `EventOozorawotobu` (Vol), `EventDiving`, `EventShopBuyCall`, `EventShopSellCall`, `EventPuzzleCall`,
`EventLiveCup`, `EventHeadingCall`, `EventEggDemoCall`, `EventPauseMoveModelEventCall` (0x5DF320).

## 6. Sauvegarde et statut du joueur

- Fichier de sauvegarde (`main`, 0x76000 = 483 328 o dans le harnais) organisé en blocs ; `MyStatus` à **0x14000** [PUBLIC: PKHeX `MyStatus6`, `SAV6AO`]. [VÉRIFIÉ: `harness/main.sav` contient le nom « Nina » à 0x14048].

| Offset dans MyStatus | Champ | Valeur dans la save de test | Source |
|---|---|---|---|
| +0x00 | TID16 | 0x17D9 | [PUBLIC PKHeX] + lu |
| +0x02 | SID16 | 0x7588 | idem |
| **+0x04** | Game | **0x1B (27 = Omega Ruby)** | [PUBLIC] + [VÉRIFIÉ live+save] |
| **+0x05** | **Gender** | **0x01 = fille** | [PUBLIC] + [VÉRIFIÉ live+save] |
| +0x06 / +0x07 | MultiplayerSpriteID 1/2 | 0x2F / 0x2F | [PUBLIC] |
| +0x08 | GameSyncID (8 o) | | [PUBLIC] |
| +0x26/+0x27 | région/pays | | [PUBLIC] |
| **+0x48** | nom du dresseur (UTF-16, 0x1A o) | « Nina » | [VÉRIFIÉ live] |

- Copie vivante : le bloc MyStatus est en mémoire (tas) à **0x08C7D350** dans mon run (octets `D9 17 88 75 1B 01 2F 2F …` ; nom UTF-16 à +0x48). [VÉRIFIÉ live: `find` du motif UTF-16 « Nina »]
  Aucun pointeur exact vers cette adresse n'a été trouvé dans `.data/.bss/tas app` → le bloc est interne à un buffer de sauvegarde. Chemin de pointeurs pour le retrouver : [INCONNU] (piste : classe `savedata::MyStatus`
  vtable **0x005E0AE4** (6 slots), `savedata::SaveData` vtable **0x005E0B24** (11 slots), `PokePartySave` 0x5E068C, `Encount` 0x5E0A24, `Misc` 0x5E0944, `Situation` 0x5E0BF8, `MoveModelSave` 0x5E064C ; chercher dans le tas les objets dont le vptr vaut ces valeurs).
- Classes de sauvegarde RTTI (toutes dérivées de `savedata::SaveDataInterface`, typeinfo 0x5C4D2C) : `MyStatus`, `Misc`, `Config`, `BOX`, `BAG`, `MYITEM`, `Encount`, `Fashion`, `Situation`, `FieldMenu`, `GameTime`, `PlayTime`, `Record`, `Zukan`,
  `PokePartySave`, `MoveModelSave`, `SubEventSaveData`, `Sodateya`, `SecretBase`… [VÉRIFIÉ statique]. `savedata::SaveData` (typeinfo 0x5C4E80) implémente `ISaveDataTotal`.
- `field::PlayerWork` (typeinfo 0x5C3F80, vtable 0x5DEBD0, 6 slots) : travail du joueur sur le terrain. [VÉRIFIÉ statique] Rôle précis : [INCONNU].

## 7. Drapeaux d'événements / cutscenes

- Les scripts de carte sont du **Pawn** (`field::script::ScriptObject : proj::pawn::PawnObject`, sous-classes `InitObject` 0x5DF380, `RegularObject` 0x5DF3A0, `InteractiveObject` 0x5DF3C0, `AIObject` 0x5DF3DC). [VÉRIFIÉ statique: RTTI]
  `AIObject/RegularObject/InteractiveObject` = types de script d'objets de carte (≈ « move code »). Les drapeaux/travail d'événement sont dans `savedata::SubEventSaveData` et `field::EventWork`
  (typeinfo 0x5C42A8, vtable 0x5DF40C, dérivé de `SaveDataInterface`). Tables de flags : [PUBLIC: PKHeX « EventWork6 / EventConst »] ; offsets en mémoire vivante : [INCONNU].
- Détection pratique de cutscene : lire `vptr(*(EM+0))` (voir §5).
