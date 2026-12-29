# FUNCTION-MAP — fonctions identifiées, par sous-système

Légende de confiance (colonne *Preuve*) : **S** = nom de classe [VÉRIFIÉ statique: RTTI] et position dans la vtable [VÉRIFIÉ statique] ; le **rôle** d'un slot est [DÉDUIT] sauf indication contraire.
Adresse : `exe` = adresse invitée absolue ; `DllXxx` = offset dans le .cro (adresse invitée = base de chargement + offset ; DllField a toujours été vu à 0x006F3000 dans nos runs).
Les fonctions non virtuelles ne sont pas nommées par le RTTI : elles apparaissent soit comme **ctor?** (fonction qui pose le vptr de la classe), soit dans la liste manuelle ci-dessous.

Fichiers machine : `symbols/symbols_named.csv` (≈20 700 noms), `symbols/function_starts.csv`, `symbols/classes.csv`.

## Fonctions nommées à la main (désassemblage + preuve live)

| Adresse | Nom proposé | Rôle | Signature supposée | Appelants/appelés | Preuve |
|---|---|---|---|---|---|
| exe 0x00106ECC | `GameManager::GameManager` | construit le GameManager, enregistre `this` dans le slot 0x62F7C4, alloue 0x5000 dans le tas | `GameManager* (GameManager*, Heap*, Heap*)` | appelé au démarrage | [VÉRIFIÉ statique: désassemblage ; slot VÉRIFIÉ live] |
| exe 0x0014E348 | `GameManager::Get` | renvoie `*(0x62F7C4)` | `GameManager* ()` | 4 utilisateurs directs | [VÉRIFIÉ statique + live] |
| exe 0x0014E358 | `GetGlobal_62F808` | renvoie `*(0x62F808)` (struct non polymorphe, 12 utilisateurs) | `void* ()` | | [VÉRIFIÉ statique] rôle [INCONNU] |
| exe 0x0011F8C0 | `field::mmodel::MoveModel::MoveModel` | constructeur (vptr 0x5DF370) | `MoveModel* (MoveModel*)` | appelle 0x12C430, helper 0x10018C | [VÉRIFIÉ statique] |
| exe 0x0012C430 | `field::mmodel::MoveModelBase::MoveModelBase` | constructeur de base : met à zéro +0x04..+0x60, vecteurs, matrices | `(MoveModelBase*)` | | [VÉRIFIÉ statique: désassemblage ; nom DÉDUIT du vptr 0x5DF360] |
| exe 0x003F4558 | `field::mmodel::MoveModel::~MoveModel` (D1) | destructeur (slot 0 de la vtable) | | | [VÉRIFIÉ statique: slot] |
| exe 0x003D655C | `field::EventMapChangeDefault::EventMapChangeDefault` | constructeur de l'événement de changement de carte standard | `(Event*, FieldManager*, ?, MapChangeParam)` | | [VÉRIFIÉ statique: stocke le vptr 0x5DF19C ; paramètres DÉDUITS] |
| exe 0x0010018C | `ctor_array_helper` (`__aeabi_vec_ctor`‑like) | construit N éléments de taille S avec un ctor | `(void*, ctor, size, n)` | MoveModel ctor | [DÉDUIT] |
| exe 0x00100000 | `_start / __ctr_start` | point d'entrée de l'exe | | appelle 0x100024 (clear bss), 0x1063D4… | [VÉRIFIÉ statique: C généré f_00100000] |
| exe 0x00100024 | `__clear_bss` | | | | [PUBLIC: symbols AS repo `config/user_symbols.txt` (même nom pour AS)] |

## Boucle de jeu / processus / événements

### `gamesystem::GameProcManager` — vtable 0x005D4570

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3AB3A0 | gamesystem::GameProcManager::~GameProcManager |
| 1 | exe 0x3AB494 | gamesystem::GameProcManager::vfn_1 |
| 2 | exe 0x1E70D0 | gamesystem::GameProcManager::vfn_2 |

### `gamesystem::GameProc` — vtable 0x005D45A4

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x1E7C74 | gamesystem::GameProc::~GameProc |
| 1 | exe 0x1E7C3C | gamesystem::GameProc::vfn_1 |
| 2 | exe 0x1E7C04 | gamesystem::GameProc::vfn_2 |
| 3 | exe 0x1E7BD8 | gamesystem::GameProc::vfn_3 |
| 4 | exe 0x1E7C00 | gamesystem::GameProc::vfn_4 |
| 5 | exe 0x1E7BF8 | gamesystem::GameProc::vfn_5 |
| 6 | exe 0x4A7130 | gamesystem::GameProc::vfn_6 |
| 7 | exe 0x1E7BF0 | gamesystem::GameProc::vfn_7 |
| 8 | exe 0x1E7BE0 | gamesystem::GameProc::vfn_8 |

### `gamesystem::GameEvent` — vtable 0x005D45D0

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x1E8294 | gamesystem::GameEvent::~GameEvent |
| 1 | exe 0x1E828C | gamesystem::GameEvent::vfn_1 |
| 2 | exe 0x1048D6 (Thumb) | gamesystem::GameEvent::vfn_2 |
| 3 | exe 0x1048D6 (Thumb) | gamesystem::GameEvent::vfn_2 |
| 4 | exe 0x1048D6 (Thumb) | gamesystem::GameEvent::vfn_2 |
| 5 | exe 0x1048D6 (Thumb) | gamesystem::GameEvent::vfn_2 |

### `gfl::proc::BaseProcess` — vtable 0x005DE504

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3AB2B8 | gfl::proc::BaseProcess::~BaseProcess |
| 1 | exe 0x3AB280 | gfl::proc::BaseProcess::vfn_1 |
| 2 | exe 0x1048D6 (Thumb) | gfl::proc::BaseProcess::vfn_2 |
| 3 | exe 0x1048D6 (Thumb) | gfl::proc::BaseProcess::vfn_2 |
| 4 | exe 0x3AB27C | gfl::proc::BaseProcess::vfn_4 |
| 5 | exe 0x1048D6 (Thumb) | gfl::proc::BaseProcess::vfn_2 |

### `gfl::proc::Manager` — vtable 0x005DE524

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3AB3A0 | gfl::proc::Manager::~Manager |
| 1 | exe 0x3AB498 | gfl::proc::Manager::vfn_1 |
| 2 | exe 0x3AB490 | gfl::proc::Manager::vfn_2 |

### `gamesystem::ForcedReturnManager` — vtable 0x005D4594

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x1E71D4 | gamesystem::ForcedReturnManager::~ForcedReturnManager |
| 1 | exe 0x1E7194 | gamesystem::ForcedReturnManager::vfn_1 |

### `field::FieldmapProc` — vtable DllField+0x1072C4

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0x1CA0C | field::FieldmapProc::~FieldmapProc |
| 1 | DllField 0x1C9D4 | field::FieldmapProc::vfn_1 |
| 2 | DllField 0x1C9A0 | field::FieldmapProc::vfn_2 |
| 3 | DllField 0x1C6DC | field::FieldmapProc::vfn_3 |
| 4 | DllField 0x1C8CC | field::FieldmapProc::vfn_4 |
| 5 | DllField 0x1C8C4 | field::FieldmapProc::vfn_5 |
| 6 | DllField 0xD9BA8 | field::FieldmapProc::vfn_6 |
| 7 | DllField 0x1C7E8 | field::FieldmapProc::vfn_7 |
| 8 | DllField 0x1C7BC | field::FieldmapProc::vfn_8 |

## Événements de champ (combat, warp, script)

### `field::EventBattleCall` — vtable 0x005DED9C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3DB594 | field::EventBattleCall::~EventBattleCall |
| 1 | exe 0x3DB584 | field::EventBattleCall::vfn_1 |
| 2 | exe 0x3DADDC | field::EventBattleCall::vfn_2 |
| 3 | exe 0x3DAE6C | field::EventBattleCall::vfn_3 |
| 4 | exe 0x3DAF34 | field::EventBattleCall::vfn_4 |
| 5 | exe 0x3DADE4 | field::EventBattleCall::vfn_5 |

### `field::EventBattleReturn` — vtable 0x005DF09C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3E8FC0 | field::EventBattleReturn::~EventBattleReturn |
| 1 | exe 0x3E8FB0 | field::EventBattleReturn::vfn_1 |
| 2 | exe 0x3E88EC | field::EventBattleReturn::vfn_2 |
| 3 | exe 0x3E88F8 | field::EventBattleReturn::vfn_3 |
| 4 | exe 0x3E8904 | field::EventBattleReturn::vfn_4 |
| 5 | exe 0x3E88F4 | field::EventBattleReturn::vfn_5 |

### `field::EventCaptureCall` — vtable 0x005DEEB4

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3DDEF8 | field::EventCaptureCall::~EventCaptureCall |
| 1 | exe 0x3DDEE8 | field::EventCaptureCall::vfn_1 |
| 2 | exe 0x3DDCCC | field::EventCaptureCall::vfn_2 |
| 3 | exe 0x3DDCD8 | field::EventCaptureCall::vfn_3 |
| 4 | exe 0x3DDCDC | field::EventCaptureCall::vfn_4 |
| 5 | exe 0x3DDCD4 | field::EventCaptureCall::vfn_5 |

### `field::EventNetworkBattleCall` — vtable 0x005DF22C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3ED620 | field::EventNetworkBattleCall::~EventNetworkBattleCall |
| 1 | exe 0x3ED610 | field::EventNetworkBattleCall::vfn_1 |
| 2 | exe 0x3ECBD4 | field::EventNetworkBattleCall::vfn_2 |
| 3 | exe 0x3ECC88 | field::EventNetworkBattleCall::vfn_3 |
| 4 | exe 0x3ECCD8 | field::EventNetworkBattleCall::vfn_4 |
| 5 | exe 0x3ECBDC | field::EventNetworkBattleCall::vfn_5 |

### `field::EventMapChangeDefault` — vtable 0x005DF19C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3EBA98 | field::EventMapChangeDefault::~EventMapChangeDefault |
| 1 | exe 0x3EBA88 | field::EventMapChangeDefault::vfn_1 |
| 2 | exe 0x3EB874 | field::EventMapChangeDefault::vfn_2 |
| 3 | exe 0x3EB880 | field::EventMapChangeDefault::vfn_3 |
| 4 | exe 0x3EB884 | field::EventMapChangeDefault::vfn_4 |
| 5 | exe 0x3EB87C | field::EventMapChangeDefault::vfn_5 |
| 6 | exe 0x3EB86C | field::EventMapChangeDefault::vfn_6 |
| 7 | exe 0x3EB870 | field::EventMapChangeDefault::vfn_7 |

### `field::EventMapChangeTeleport` — vtable 0x005DF204

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3EC218 | field::EventMapChangeTeleport::~EventMapChangeTeleport |
| 1 | exe 0x3EC208 | field::EventMapChangeTeleport::vfn_1 |
| 2 | exe 0x3EB874 | field::EventMapChangeTeleport::vfn_2 |
| 3 | exe 0x3EB880 | field::EventMapChangeTeleport::vfn_3 |
| 4 | exe 0x3EB884 | field::EventMapChangeTeleport::vfn_4 |
| 5 | exe 0x3EB87C | field::EventMapChangeTeleport::vfn_5 |
| 6 | exe 0x3EC0D8 | field::EventMapChangeTeleport::vfn_6 |
| 7 | exe 0x3EC170 | field::EventMapChangeTeleport::vfn_7 |

### `field::EventMapChangeCore` — vtable 0x005DF0FC

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3EA440 | field::EventMapChangeCore::~EventMapChangeCore |
| 1 | exe 0x3EA430 | field::EventMapChangeCore::vfn_1 |
| 2 | exe 0x3EA244 | field::EventMapChangeCore::vfn_2 |
| 3 | exe 0x3EA250 | field::EventMapChangeCore::vfn_3 |
| 4 | exe 0x3EA254 | field::EventMapChangeCore::vfn_4 |
| 5 | exe 0x3EA24C | field::EventMapChangeCore::vfn_5 |

### `field::EventScriptCall` — vtable 0x005DEE28

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3DC3C8 | field::EventScriptCall::~EventScriptCall |
| 1 | exe 0x3DC3B8 | field::EventScriptCall::vfn_1 |
| 2 | exe 0x3DC110 | field::EventScriptCall::vfn_2 |
| 3 | exe 0x3DC11C | field::EventScriptCall::vfn_3 |
| 4 | exe 0x3DC120 | field::EventScriptCall::vfn_4 |
| 5 | exe 0x3DC118 | field::EventScriptCall::vfn_5 |

### `field::EventProcessCall` — vtable 0x005DEF34

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3E0918 | field::EventProcessCall::~EventProcessCall |
| 1 | exe 0x3E0908 | field::EventProcessCall::vfn_1 |
| 2 | exe 0x3E08DC | field::EventProcessCall::vfn_2 |
| 3 | exe 0x3E08E8 | field::EventProcessCall::vfn_3 |
| 4 | exe 0x3E08EC | field::EventProcessCall::vfn_4 |
| 5 | exe 0x3E08E4 | field::EventProcessCall::vfn_5 |

### `field::EventSubScreen::EventFieldMenu` — vtable 0x005DED7C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3D7C68 | field::EventSubScreen::EventFieldMenu::~EventFieldMenu |
| 1 | exe 0x3D7C58 | field::EventSubScreen::EventFieldMenu::vfn_1 |
| 2 | exe 0x3D7A90 | field::EventSubScreen::EventFieldMenu::vfn_2 |
| 3 | exe 0x3D7AAC | field::EventSubScreen::EventFieldMenu::vfn_3 |
| 4 | exe 0x3D7ABC | field::EventSubScreen::EventFieldMenu::vfn_4 |
| 5 | exe 0x3D7A98 | field::EventSubScreen::EventFieldMenu::vfn_5 |

### `field::EventEncountEffect` — vtable DllField+0x107664

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0x29D08 | field::EventEncountEffect::~EventEncountEffect |
| 1 | DllField 0x29CF8 | field::EventEncountEffect::vfn_1 |
| 2 | DllField 0x29A9C | field::EventEncountEffect::vfn_2 |
| 3 | DllField 0x29AA8 | field::EventEncountEffect::vfn_3 |
| 4 | DllField 0x29B14 | field::EventEncountEffect::vfn_4 |
| 5 | DllField 0x29AA4 | field::EventEncountEffect::vfn_5 |

### `field::EventBattleDll` — vtable 0x005DECB4

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3D465C | field::EventBattleDll::~EventBattleDll |
| 1 | exe 0x3D464C | field::EventBattleDll::vfn_1 |
| 2 | exe 0x3D43E8 | field::EventBattleDll::vfn_2 |
| 3 | exe 0x3D43F4 | field::EventBattleDll::vfn_3 |
| 4 | exe 0x3D43F8 | field::EventBattleDll::vfn_4 |
| 5 | exe 0x3D43F0 | field::EventBattleDll::vfn_5 |

## Objets de champ (MoveModel)

### `field::mmodel::MoveModelBase` — vtable 0x005DF360

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3F4558 | field::mmodel::MoveModelBase::~MoveModelBase |
| 1 | exe 0x1048D6 (Thumb) | field::mmodel::MoveModelBase::vfn_1 |

### `field::mmodel::MoveModel` — vtable 0x005DF370

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3F4558 | field::mmodel::MoveModelBase::~MoveModelBase |
| 1 | exe 0x4E3F98 | field::mmodel::MoveModel::vfn_1 |

### `field::PlayerWork` — vtable 0x005DEBD0

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3C88EC | field::PlayerWork::~PlayerWork |
| 1 | exe 0x3C88E8 | field::PlayerWork::vfn_1 |
| 2 | exe 0x300B1C | field::PlayerWork::vfn_2 |
| 3 | exe 0x3C88E0 | field::PlayerWork::vfn_3 |
| 4 | exe 0x3C885C | field::PlayerWork::vfn_4 |
| 5 | exe 0x3C8898 | field::PlayerWork::vfn_5 |

### `field::mmodel::DrawCodeHero` — vtable DllField+0x107C84

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0x39D90 | field::mmodel::DrawCodeHero::~DrawCodeHero |
| 1 | DllField 0x39D8C | field::mmodel::DrawCodeHero::vfn_1 |
| 2 | DllField 0xDB418 | field::mmodel::DrawCodeHero::vfn_2 |
| 3 | DllField 0xDB42C | field::mmodel::DrawCodeHero::vfn_3 |
| 4 | DllField 0xDB448 | field::mmodel::DrawCodeHero::vfn_4 |
| 5 | DllField 0xDB3CC | field::mmodel::DrawCodeHero::vfn_5 |
| 6 | DllField 0xDB7D8 | field::mmodel::DrawCodeHero::vfn_6 |
| 7 | DllField 0xDB420 | field::mmodel::DrawCodeHero::vfn_7 |
| 8 | DllField 0xDB410 | field::mmodel::DrawCodeHero::vfn_8 |

### `field::mmodel::MoveCodeTrainerPair` — vtable DllField+0x109418

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0x45708 | field::mmodel::MoveCodeTrainerPair::~MoveCodeTrainerPair |
| 1 | DllField 0x45704 | field::mmodel::MoveCodeTrainerPair::vfn_1 |
| 2 | DllField 0xE02C4 | field::mmodel::MoveCodeTrainerPair::vfn_2 |
| 3 | DllField 0xE0064 | field::mmodel::MoveCodeTrainerPair::vfn_3 |
| 4 | DllField 0xE0100 | field::mmodel::MoveCodeTrainerPair::vfn_4 |
| 5 | DllField 0xE021C | field::mmodel::MoveCodeTrainerPair::vfn_5 |
| 6 | DllField 0xE0228 | field::mmodel::MoveCodeTrainerPair::vfn_6 |

- `field::script::ScriptObject` (exe) : pas de vtable trouvée.
### `field::script::AIObject` — vtable 0x005DF3DC

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x400EF0 | field::script::AIObject::~AIObject |
| 1 | exe 0x400EE0 | field::script::AIObject::vfn_1 |
| 2 | exe 0x400D20 | field::script::AIObject::vfn_2 |
| 3 | exe 0x400E4C | field::script::AIObject::vfn_3 |
| 4 | exe 0x3AAFC8 | field::script::AIObject::vfn_4 |
| 5 | exe 0x400DB0 | field::script::AIObject::vfn_5 |

### `field::script::InteractiveObject` — vtable 0x005DF3C0

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3FCBBC | field::script::InteractiveObject::~InteractiveObject |
| 1 | exe 0x3FCBAC | field::script::InteractiveObject::vfn_1 |
| 2 | exe 0x3FCA2C | field::script::InteractiveObject::vfn_2 |
| 3 | exe 0x3FCAC4 | field::script::InteractiveObject::vfn_3 |
| 4 | exe 0x3AAFC8 | field::script::InteractiveObject::vfn_4 |

### `field::script::RegularObject` — vtable 0x005DF3A0

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3FBE70 | field::script::RegularObject::~RegularObject |
| 1 | exe 0x3FBE60 | field::script::RegularObject::vfn_1 |
| 2 | exe 0x3FBDC8 | field::script::RegularObject::vfn_2 |
| 3 | exe 0x3FBE38 | field::script::RegularObject::vfn_3 |
| 4 | exe 0x3AAFC8 | field::script::RegularObject::vfn_4 |
| 5 | exe 0x3FBDEC | field::script::RegularObject::vfn_5 |

## Sauvegarde / joueur / équipe

### `savedata::SaveData` — vtable 0x005E0B24

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x465600 | savedata::SaveData::~SaveData |
| 1 | exe 0x465558 | savedata::SaveData::vfn_1 |
| 2 | exe 0x4EA998 | savedata::SaveData::vfn_2 |
| 3 | exe 0x465284 | savedata::SaveData::vfn_3 |
| 4 | exe 0x4EA990 | savedata::SaveData::vfn_4 |
| 5 | exe 0x4654F4 | savedata::SaveData::vfn_5 |
| 6 | exe 0x4EA9AC | savedata::SaveData::vfn_6 |
| 7 | exe 0x4652D4 | savedata::SaveData::vfn_7 |
| 8 | exe 0x4652C0 | savedata::SaveData::vfn_8 |
| 9 | exe 0x465544 | savedata::SaveData::vfn_9 |
| 10 | exe 0x465270 | savedata::SaveData::vfn_10 |

### `savedata::MyStatus` — vtable 0x005E0AE4

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x4650C4 | savedata::MyStatus::~MyStatus |
| 1 | exe 0x4650C0 | savedata::MyStatus::vfn_1 |
| 2 | exe 0x46507C | savedata::MyStatus::vfn_2 |
| 3 | exe 0x465074 | savedata::MyStatus::vfn_3 |
| 4 | exe 0x464930 | savedata::MyStatus::vfn_4 |
| 5 | exe 0x121330 | savedata::MyStatus::vfn_5 |

### `savedata::PokePartySave` — vtable 0x005E068C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x45C7B8 | savedata::PokePartySave::~PokePartySave |
| 1 | exe 0x45C7B4 | savedata::PokePartySave::vfn_1 |
| 2 | exe 0x45C7A4 | savedata::PokePartySave::vfn_2 |
| 3 | exe 0x45C79C | savedata::PokePartySave::vfn_3 |
| 4 | exe 0x45C72C | savedata::PokePartySave::vfn_4 |
| 5 | exe 0x45C738 | savedata::PokePartySave::vfn_5 |

### `savedata::Encount` — vtable 0x005E0A24

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x464000 | savedata::Encount::~Encount |
| 1 | exe 0x463FFC | savedata::Encount::vfn_1 |
| 2 | exe 0x463FF0 | savedata::Encount::vfn_2 |
| 3 | exe 0x463FE8 | savedata::Encount::vfn_3 |
| 4 | exe 0x463F20 | savedata::Encount::vfn_4 |
| 5 | exe 0x463F78 | savedata::Encount::vfn_5 |

### `savedata::Situation` — vtable 0x005E0BF8

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x466F30 | savedata::Situation::~Situation |
| 1 | exe 0x466F20 | savedata::Situation::vfn_1 |
| 2 | exe 0x466EFC | savedata::Situation::vfn_2 |
| 3 | exe 0x466EF4 | savedata::Situation::vfn_3 |
| 4 | exe 0x466DE4 | savedata::Situation::vfn_4 |
| 5 | exe 0x466ED4 | savedata::Situation::vfn_5 |

### `savedata::Misc` — vtable 0x005E0944

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x462AE4 | savedata::Misc::~Misc |
| 1 | exe 0x462AE0 | savedata::Misc::vfn_1 |
| 2 | exe 0x462A80 | savedata::Misc::vfn_2 |
| 3 | exe 0x462A78 | savedata::Misc::vfn_3 |
| 4 | exe 0x462620 | savedata::Misc::vfn_4 |
| 5 | exe 0x121028 | savedata::Misc::vfn_5 |

### `savedata::MoveModelSave` — vtable 0x005E064C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x45C6C0 | savedata::MoveModelSave::~MoveModelSave |
| 1 | exe 0x45C6BC | savedata::MoveModelSave::vfn_1 |
| 2 | exe 0x45C6B0 | savedata::MoveModelSave::vfn_2 |
| 3 | exe 0x45C6A8 | savedata::MoveModelSave::vfn_3 |
| 4 | exe 0x45C2CC | savedata::MoveModelSave::vfn_4 |
| 5 | exe 0x45C678 | savedata::MoveModelSave::vfn_5 |

### `savedata::PlayTime` — vtable 0x005E0B04

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x46526C | savedata::PlayTime::~PlayTime |
| 1 | exe 0x465268 | savedata::PlayTime::vfn_1 |
| 2 | exe 0x465260 | savedata::PlayTime::vfn_2 |
| 3 | exe 0x465258 | savedata::PlayTime::vfn_3 |
| 4 | exe 0x4650E8 | savedata::PlayTime::vfn_4 |
| 5 | exe 0x465248 | savedata::PlayTime::vfn_5 |

### `field::EventWork` — vtable 0x005DF40C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x406F3C | field::EventWork::~EventWork |
| 1 | exe 0x406F38 | field::EventWork::vfn_1 |
| 2 | exe 0x11EF3C | field::EventWork::vfn_2 |
| 3 | exe 0x406F30 | field::EventWork::vfn_3 |
| 4 | exe 0x406B24 | field::EventWork::vfn_4 |
| 5 | exe 0x11FAC8 | field::EventWork::vfn_5 |

### `pml::pokepara::PokemonParam` — vtable 0x005DE6AC

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x12FC78 | pml::pokepara::PokemonParam::~PokemonParam |
| 1 | exe 0x3B58A8 | pml::pokepara::PokemonParam::vfn_1 |
| 2 | exe 0x3B2640 | pml::pokepara::PokemonParam::vfn_2 |

### `pml::pokepara::CoreParam` — vtable 0x005DE6E4

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3B345C | pml::pokepara::CoreParam::~CoreParam |
| 1 | exe 0x3B58AC | pml::pokepara::CoreParam::vfn_1 |
| 2 | exe 0x3B5840 | pml::pokepara::CoreParam::vfn_2 |

## Habillage / genre du joueur

### `xy_system::dress_up::DressUpManager` — vtable 0x005E1740

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x49575C | xy_system::dress_up::DressUpManager::~DressUpManager |
| 1 | exe 0x495708 | xy_system::dress_up::DressUpManager::vfn_1 |

### `xy_system::dress_up::DressUpIHero` — vtable 0x005E1600

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x494218 | xy_system::dress_up::DressUpIHero::~DressUpIHero |
| 1 | exe 0x4941B4 | xy_system::dress_up::DressUpIHero::vfn_1 |
| 2 | exe 0x492E70 | xy_system::dress_up::DressUpIHero::vfn_2 |
| 3 | exe 0x492FF4 | xy_system::dress_up::DressUpIHero::vfn_3 |
| 4 | exe 0x4EE828 | xy_system::dress_up::DressUpIHero::vfn_4 |
| 5 | exe 0x4EE844 | xy_system::dress_up::DressUpIHero::vfn_5 |
| 6 | exe 0x4EE7D8 | xy_system::dress_up::DressUpIHero::vfn_6 |
| 7 | exe 0x49324C | xy_system::dress_up::DressUpIHero::vfn_7 |
| 8 | exe 0x4938BC | xy_system::dress_up::DressUpIHero::vfn_8 |
| 9 | exe 0x493370 | xy_system::dress_up::DressUpIHero::vfn_9 |
| 10 | exe 0x4921D4 | xy_system::dress_up::DressUpIHero::vfn_10 |
| 11 | exe 0x49263C | xy_system::dress_up::DressUpIHero::vfn_11 |
| 12 | exe 0x492384 | xy_system::dress_up::DressUpIHero::vfn_12 |
| 13 | exe 0x4924FC | xy_system::dress_up::DressUpIHero::vfn_13 |
| 14 | exe 0x49225C | xy_system::dress_up::DressUpIHero::vfn_14 |
| 15 | exe 0x493EA0 | xy_system::dress_up::DressUpIHero::vfn_15 |
| 16 | exe 0x494AE4 | xy_system::dress_up::DressUpIHero::vfn_16 |
| 17 | exe 0x492698 | xy_system::dress_up::DressUpIHero::vfn_17 |
| 18 | exe 0x492804 | xy_system::dress_up::DressUpIHero::vfn_18 |
| 19 | exe 0x49268C | xy_system::dress_up::DressUpIHero::vfn_19 |
| 20 | exe 0x49285C | xy_system::dress_up::DressUpIHero::vfn_20 |
| 21 | exe 0x493F20 | xy_system::dress_up::DressUpIHero::vfn_21 |
| 22 | exe 0x4924DC | xy_system::dress_up::DressUpIHero::vfn_22 |
| 23 | exe 0x4EE7B0 | xy_system::dress_up::DressUpIHero::vfn_23 |
| 24 | exe 0x4924BC | xy_system::dress_up::DressUpIHero::vfn_24 |
| 25 | exe 0x4EE790 | xy_system::dress_up::DressUpIHero::vfn_25 |
| 26 | exe 0x492F9C | xy_system::dress_up::DressUpIHero::vfn_26 |
| 27 | exe 0x4EE800 | xy_system::dress_up::DressUpIHero::vfn_27 |
| 28 | exe 0x4EE830 | xy_system::dress_up::DressUpIHero::vfn_28 |
| 29 | exe 0x4EE7F8 | xy_system::dress_up::DressUpIHero::vfn_29 |
| 30 | exe 0x4EE788 | xy_system::dress_up::DressUpIHero::vfn_30 |
| 31 | exe 0x4EE7D0 | xy_system::dress_up::DressUpIHero::vfn_31 |
| 32 | exe 0x49257C | xy_system::dress_up::DressUpIHero::vfn_32 |
| 33 | exe 0x4923E4 | xy_system::dress_up::DressUpIHero::vfn_33 |
| 34 | exe 0x492D18 | xy_system::dress_up::DressUpIHero::vfn_34 |
| 35 | exe 0x492918 | xy_system::dress_up::DressUpIHero::vfn_35 |
| 36 | exe 0x4922D4 | xy_system::dress_up::DressUpIHero::vfn_36 |
| 37 | exe 0x492764 | xy_system::dress_up::DressUpIHero::vfn_37 |
| 38 | exe 0x4EE808 | xy_system::dress_up::DressUpIHero::vfn_38 |

### `xy_system::dress_up::DressUpIHeroine` — vtable 0x005E1750

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x497C94 | xy_system::dress_up::DressUpIHeroine::~DressUpIHeroine |
| 1 | exe 0x497C30 | xy_system::dress_up::DressUpIHeroine::vfn_1 |
| 2 | exe 0x4968F8 | xy_system::dress_up::DressUpIHeroine::vfn_2 |
| 3 | exe 0x496A7C | xy_system::dress_up::DressUpIHeroine::vfn_3 |
| 4 | exe 0x4EE93C | xy_system::dress_up::DressUpIHeroine::vfn_4 |
| 5 | exe 0x4EE958 | xy_system::dress_up::DressUpIHeroine::vfn_5 |
| 6 | exe 0x4EE8EC | xy_system::dress_up::DressUpIHeroine::vfn_6 |
| 7 | exe 0x496CD4 | xy_system::dress_up::DressUpIHeroine::vfn_7 |
| 8 | exe 0x497358 | xy_system::dress_up::DressUpIHeroine::vfn_8 |
| 9 | exe 0x496DF8 | xy_system::dress_up::DressUpIHeroine::vfn_9 |
| 10 | exe 0x495858 | xy_system::dress_up::DressUpIHeroine::vfn_10 |
| 11 | exe 0x495CB4 | xy_system::dress_up::DressUpIHeroine::vfn_11 |
| 12 | exe 0x4959FC | xy_system::dress_up::DressUpIHeroine::vfn_12 |
| 13 | exe 0x495B74 | xy_system::dress_up::DressUpIHeroine::vfn_13 |
| 14 | exe 0x4958E0 | xy_system::dress_up::DressUpIHeroine::vfn_14 |
| 15 | exe 0x49793C | xy_system::dress_up::DressUpIHeroine::vfn_15 |
| 16 | exe 0x494AE4 | xy_system::dress_up::DressUpIHeroine::vfn_16 |
| 17 | exe 0x495D58 | xy_system::dress_up::DressUpIHeroine::vfn_17 |
| 18 | exe 0x4961DC | xy_system::dress_up::DressUpIHeroine::vfn_18 |
| 19 | exe 0x495D04 | xy_system::dress_up::DressUpIHeroine::vfn_19 |
| 20 | exe 0x496234 | xy_system::dress_up::DressUpIHeroine::vfn_20 |
| 21 | exe 0x4979BC | xy_system::dress_up::DressUpIHeroine::vfn_21 |
| 22 | exe 0x495B54 | xy_system::dress_up::DressUpIHeroine::vfn_22 |
| 23 | exe 0x4EE8C4 | xy_system::dress_up::DressUpIHeroine::vfn_23 |
| 24 | exe 0x495B34 | xy_system::dress_up::DressUpIHeroine::vfn_24 |
| 25 | exe 0x4EE8A4 | xy_system::dress_up::DressUpIHeroine::vfn_25 |
| 26 | exe 0x496A24 | xy_system::dress_up::DressUpIHeroine::vfn_26 |
| 27 | exe 0x4EE914 | xy_system::dress_up::DressUpIHeroine::vfn_27 |
| 28 | exe 0x4EE944 | xy_system::dress_up::DressUpIHeroine::vfn_28 |
| 29 | exe 0x4EE90C | xy_system::dress_up::DressUpIHeroine::vfn_29 |
| 30 | exe 0x4EE89C | xy_system::dress_up::DressUpIHeroine::vfn_30 |
| 31 | exe 0x4EE8E4 | xy_system::dress_up::DressUpIHeroine::vfn_31 |
| 32 | exe 0x495BF4 | xy_system::dress_up::DressUpIHeroine::vfn_32 |
| 33 | exe 0x495A5C | xy_system::dress_up::DressUpIHeroine::vfn_33 |
| 34 | exe 0x4966BC | xy_system::dress_up::DressUpIHeroine::vfn_34 |
| 35 | exe 0x4962F0 | xy_system::dress_up::DressUpIHeroine::vfn_35 |
| 36 | exe 0x495958 | xy_system::dress_up::DressUpIHeroine::vfn_36 |
| 37 | exe 0x49613C | xy_system::dress_up::DressUpIHeroine::vfn_37 |
| 38 | exe 0x4EE91C | xy_system::dress_up::DressUpIHeroine::vfn_38 |

### `xy_system::dress_up::DressUpFieldHeroCore` — vtable 0x005E199C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x49885C | xy_system::dress_up::DressUpFieldHeroCore::~DressUpFieldHeroCore |
| 1 | exe 0x499A7C | xy_system::dress_up::DressUpFieldHeroCore::vfn_1 |
| 2 | exe 0x498728 | xy_system::dress_up::DressUpFieldHeroCore::vfn_2 |
| 3 | exe 0x497CF4 | xy_system::dress_up::DressUpFieldHeroCore::vfn_3 |
| 4 | exe 0x498600 | xy_system::dress_up::DressUpFieldHeroCore::vfn_4 |
| 5 | exe 0x4987D0 | xy_system::dress_up::DressUpFieldHeroCore::vfn_5 |

### `xy_system::dress_up::DressUpFieldHeroineCore` — vtable 0x005E1A4C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x4997BC | xy_system::dress_up::DressUpFieldHeroineCore::~DressUpFieldHeroineCore |
| 1 | exe 0x4A05EC | xy_system::dress_up::DressUpFieldHeroineCore::vfn_1 |
| 2 | exe 0x499688 | xy_system::dress_up::DressUpFieldHeroineCore::vfn_2 |
| 3 | exe 0x498C4C | xy_system::dress_up::DressUpFieldHeroineCore::vfn_3 |
| 4 | exe 0x499560 | xy_system::dress_up::DressUpFieldHeroineCore::vfn_4 |
| 5 | exe 0x499730 | xy_system::dress_up::DressUpFieldHeroineCore::vfn_5 |

### `xy_system::dress_up::DressUpBattleHero` — vtable 0x005E1814

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x498AB8 | xy_system::dress_up::DressUpBattleHero::~DressUpBattleHero |
| 1 | exe 0x498A54 | xy_system::dress_up::DressUpBattleHero::vfn_1 |
| 2 | exe 0x492E70 | xy_system::dress_up::DressUpBattleHero::vfn_2 |
| 3 | exe 0x492FF4 | xy_system::dress_up::DressUpBattleHero::vfn_3 |
| 4 | exe 0x4EE828 | xy_system::dress_up::DressUpBattleHero::vfn_4 |
| 5 | exe 0x4EE844 | xy_system::dress_up::DressUpBattleHero::vfn_5 |
| 6 | exe 0x4EE7D8 | xy_system::dress_up::DressUpBattleHero::vfn_6 |
| 7 | exe 0x49324C | xy_system::dress_up::DressUpBattleHero::vfn_7 |
| 8 | exe 0x4938BC | xy_system::dress_up::DressUpBattleHero::vfn_8 |
| 9 | exe 0x493370 | xy_system::dress_up::DressUpBattleHero::vfn_9 |
| 10 | exe 0x4921D4 | xy_system::dress_up::DressUpBattleHero::vfn_10 |
| 11 | exe 0x49263C | xy_system::dress_up::DressUpBattleHero::vfn_11 |
| 12 | exe 0x492384 | xy_system::dress_up::DressUpBattleHero::vfn_12 |
| 13 | exe 0x4924FC | xy_system::dress_up::DressUpBattleHero::vfn_13 |
| 14 | exe 0x49225C | xy_system::dress_up::DressUpBattleHero::vfn_14 |
| 15 | exe 0x493EA0 | xy_system::dress_up::DressUpBattleHero::vfn_15 |
| 16 | exe 0x494AE4 | xy_system::dress_up::DressUpBattleHero::vfn_16 |
| 17 | exe 0x492698 | xy_system::dress_up::DressUpBattleHero::vfn_17 |
| 18 | exe 0x492804 | xy_system::dress_up::DressUpBattleHero::vfn_18 |
| 19 | exe 0x49268C | xy_system::dress_up::DressUpBattleHero::vfn_19 |
| 20 | exe 0x49285C | xy_system::dress_up::DressUpBattleHero::vfn_20 |
| 21 | exe 0x493F20 | xy_system::dress_up::DressUpBattleHero::vfn_21 |
| 22 | exe 0x4924DC | xy_system::dress_up::DressUpBattleHero::vfn_22 |
| 23 | exe 0x4EE7B0 | xy_system::dress_up::DressUpBattleHero::vfn_23 |
| 24 | exe 0x4924BC | xy_system::dress_up::DressUpBattleHero::vfn_24 |
| 25 | exe 0x4EE790 | xy_system::dress_up::DressUpBattleHero::vfn_25 |
| 26 | exe 0x492F9C | xy_system::dress_up::DressUpBattleHero::vfn_26 |
| 27 | exe 0x4EE800 | xy_system::dress_up::DressUpBattleHero::vfn_27 |
| 28 | exe 0x4EE830 | xy_system::dress_up::DressUpBattleHero::vfn_28 |
| 29 | exe 0x4EE7F8 | xy_system::dress_up::DressUpBattleHero::vfn_29 |
| 30 | exe 0x4EE788 | xy_system::dress_up::DressUpBattleHero::vfn_30 |
| 31 | exe 0x4EE7D0 | xy_system::dress_up::DressUpBattleHero::vfn_31 |
| 32 | exe 0x49257C | xy_system::dress_up::DressUpBattleHero::vfn_32 |
| 33 | exe 0x4923E4 | xy_system::dress_up::DressUpBattleHero::vfn_33 |
| 34 | exe 0x492D18 | xy_system::dress_up::DressUpBattleHero::vfn_34 |
| 35 | exe 0x492918 | xy_system::dress_up::DressUpBattleHero::vfn_35 |
| 36 | exe 0x4922D4 | xy_system::dress_up::DressUpBattleHero::vfn_36 |
| 37 | exe 0x492764 | xy_system::dress_up::DressUpBattleHero::vfn_37 |
| 38 | exe 0x4EE808 | xy_system::dress_up::DressUpBattleHero::vfn_38 |

### `xy_system::dress_up::DressUpBattleHeroine` — vtable 0x005E18F8

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x499A20 | xy_system::dress_up::DressUpBattleHeroine::~DressUpBattleHeroine |
| 1 | exe 0x4999BC | xy_system::dress_up::DressUpBattleHeroine::vfn_1 |
| 2 | exe 0x4968F8 | xy_system::dress_up::DressUpBattleHeroine::vfn_2 |
| 3 | exe 0x496A7C | xy_system::dress_up::DressUpBattleHeroine::vfn_3 |
| 4 | exe 0x4EE93C | xy_system::dress_up::DressUpBattleHeroine::vfn_4 |
| 5 | exe 0x4EE958 | xy_system::dress_up::DressUpBattleHeroine::vfn_5 |
| 6 | exe 0x4EE8EC | xy_system::dress_up::DressUpBattleHeroine::vfn_6 |
| 7 | exe 0x496CD4 | xy_system::dress_up::DressUpBattleHeroine::vfn_7 |
| 8 | exe 0x497358 | xy_system::dress_up::DressUpBattleHeroine::vfn_8 |
| 9 | exe 0x496DF8 | xy_system::dress_up::DressUpBattleHeroine::vfn_9 |
| 10 | exe 0x495858 | xy_system::dress_up::DressUpBattleHeroine::vfn_10 |
| 11 | exe 0x495CB4 | xy_system::dress_up::DressUpBattleHeroine::vfn_11 |
| 12 | exe 0x4959FC | xy_system::dress_up::DressUpBattleHeroine::vfn_12 |
| 13 | exe 0x495B74 | xy_system::dress_up::DressUpBattleHeroine::vfn_13 |
| 14 | exe 0x4958E0 | xy_system::dress_up::DressUpBattleHeroine::vfn_14 |
| 15 | exe 0x49793C | xy_system::dress_up::DressUpBattleHeroine::vfn_15 |
| 16 | exe 0x494AE4 | xy_system::dress_up::DressUpBattleHeroine::vfn_16 |
| 17 | exe 0x495D58 | xy_system::dress_up::DressUpBattleHeroine::vfn_17 |
| 18 | exe 0x4961DC | xy_system::dress_up::DressUpBattleHeroine::vfn_18 |
| 19 | exe 0x495D04 | xy_system::dress_up::DressUpBattleHeroine::vfn_19 |
| 20 | exe 0x496234 | xy_system::dress_up::DressUpBattleHeroine::vfn_20 |
| 21 | exe 0x4979BC | xy_system::dress_up::DressUpBattleHeroine::vfn_21 |
| 22 | exe 0x495B54 | xy_system::dress_up::DressUpBattleHeroine::vfn_22 |
| 23 | exe 0x4EE8C4 | xy_system::dress_up::DressUpBattleHeroine::vfn_23 |
| 24 | exe 0x495B34 | xy_system::dress_up::DressUpBattleHeroine::vfn_24 |
| 25 | exe 0x4EE8A4 | xy_system::dress_up::DressUpBattleHeroine::vfn_25 |
| 26 | exe 0x496A24 | xy_system::dress_up::DressUpBattleHeroine::vfn_26 |
| 27 | exe 0x4EE914 | xy_system::dress_up::DressUpBattleHeroine::vfn_27 |
| 28 | exe 0x4EE944 | xy_system::dress_up::DressUpBattleHeroine::vfn_28 |
| 29 | exe 0x4EE90C | xy_system::dress_up::DressUpBattleHeroine::vfn_29 |
| 30 | exe 0x4EE89C | xy_system::dress_up::DressUpBattleHeroine::vfn_30 |
| 31 | exe 0x4EE8E4 | xy_system::dress_up::DressUpBattleHeroine::vfn_31 |
| 32 | exe 0x495BF4 | xy_system::dress_up::DressUpBattleHeroine::vfn_32 |
| 33 | exe 0x495A5C | xy_system::dress_up::DressUpBattleHeroine::vfn_33 |
| 34 | exe 0x4966BC | xy_system::dress_up::DressUpBattleHeroine::vfn_34 |
| 35 | exe 0x4962F0 | xy_system::dress_up::DressUpBattleHeroine::vfn_35 |
| 36 | exe 0x495958 | xy_system::dress_up::DressUpBattleHeroine::vfn_36 |
| 37 | exe 0x49613C | xy_system::dress_up::DressUpBattleHeroine::vfn_37 |
| 38 | exe 0x4EE91C | xy_system::dress_up::DressUpBattleHeroine::vfn_38 |

### `app::kisekae::Manager` — vtable 0x005DD2D0

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3666C4 | app::kisekae::Manager::~Manager |
| 1 | exe 0x3666C0 | app::kisekae::Manager::vfn_1 |

## Caméra

### `field::FieldStereoCamera` — vtable DllField+0x1075EC

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0x29374 | field::FieldStereoCamera::~FieldStereoCamera |
| 1 | DllField 0x29348 | field::FieldStereoCamera::vfn_1 |
| 2 | DllField 0x291DC | field::FieldStereoCamera::vfn_2 |
| 3 | exe 0x39FD98 | field::FieldStereoCamera::vfn_3 |
| 4 | DllField 0x88F88 | field::FieldStereoCamera::vfn_4 |
| 5 | exe 0x39FD40 | field::FieldStereoCamera::vfn_5 |
| 6 | exe 0x4CEC3C | field::FieldStereoCamera::vfn_6 |
| 7 | exe 0x39FD3C | field::FieldStereoCamera::vfn_7 |
| 8 | exe 0x4CECA0 | field::FieldStereoCamera::vfn_8 |
| 9 | DllField 0xD8E84 | field::FieldStereoCamera::vfn_9 |
| 10 | DllField 0xD8ECC | field::FieldStereoCamera::vfn_10 |
| 11 | exe 0x377F38 | field::FieldStereoCamera::vfn_11 |
| 12 | exe 0x377BA8 | field::FieldStereoCamera::vfn_12 |
| 13 | DllField 0x290A0 | field::FieldStereoCamera::vfn_13 |
| 14 | DllField 0x290B8 | field::FieldStereoCamera::vfn_14 |
| 15 | DllField 0x290D0 | field::FieldStereoCamera::vfn_15 |
| 16 | DllField 0x892EC | field::FieldStereoCamera::vfn_16 |
| 17 | DllField 0x28F90 | field::FieldStereoCamera::vfn_17 |
| 18 | exe 0x37797C | field::FieldStereoCamera::vfn_18 |
| 19 | DllField 0xD9FB4 | field::FieldStereoCamera::vfn_19 |
| 20 | DllField 0x1529C | field::FieldStereoCamera::vfn_20 |
| 21 | DllField 0xD8E0C | field::FieldStereoCamera::vfn_21 |
| 22 | exe 0x377F7C | field::FieldStereoCamera::vfn_22 |
| 23 | exe 0x377BC8 | field::FieldStereoCamera::vfn_23 |
| 24 | exe 0x377C74 | field::FieldStereoCamera::vfn_24 |
| 25 | exe 0x377E1C | field::FieldStereoCamera::vfn_25 |
| 26 | exe 0x377850 | field::FieldStereoCamera::vfn_26 |
| 27 | DllField 0x29144 | field::FieldStereoCamera::vfn_27 |

### `field::FieldCameraSetting` — vtable DllField+0x107684

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0x29D70 | field::FieldCameraSetting::~FieldCameraSetting |
| 1 | DllField 0x29D4C | field::FieldCameraSetting::vfn_1 |

### `field::CCameraULCDTarget` — vtable DllField+0x10748C

| slot | adresse | nom |
|---|---|---|
| 0 | DllField 0xD9F24 | field::CCameraULCDTarget::vfn_0 |

### `xy_system::CCameraULCD` — vtable 0x005E0D14

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x4EC530 | xy_system::CCameraULCD::vfn_0 |

### `gfl::grp::g3d::Camera` — vtable 0x005DDD6C

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x394814 | gfl::grp::g3d::Camera::~Camera |
| 1 | exe 0x394804 | gfl::grp::g3d::Camera::vfn_1 |
| 2 | exe 0x3945D4 | gfl::grp::g3d::Camera::vfn_2 |
| 3 | exe 0x39FD98 | gfl::grp::g3d::Camera::vfn_3 |
| 4 | exe 0x3944A4 | gfl::grp::g3d::Camera::vfn_4 |
| 5 | exe 0x39FD40 | gfl::grp::g3d::Camera::vfn_5 |
| 6 | exe 0x4CEC3C | gfl::grp::g3d::Camera::vfn_6 |
| 7 | exe 0x39FD3C | gfl::grp::g3d::Camera::vfn_7 |
| 8 | exe 0x4CECA0 | gfl::grp::g3d::Camera::vfn_8 |
| 9 | exe 0x4CB7E0 | gfl::grp::g3d::Camera::vfn_9 |
| 10 | exe 0x4CEC50 | gfl::grp::g3d::Camera::vfn_10 |
| 11 | exe 0x3943B0 | gfl::grp::g3d::Camera::vfn_11 |
| 12 | exe 0x393F20 | gfl::grp::g3d::Camera::vfn_12 |
| 13 | exe 0x393250 | gfl::grp::g3d::Camera::vfn_13 |
| 14 | exe 0x3932A4 | gfl::grp::g3d::Camera::vfn_14 |
| 15 | exe 0x393D3C | gfl::grp::g3d::Camera::vfn_15 |
| 16 | exe 0x31518C | gfl::grp::g3d::Camera::vfn_16 |
| 17 | exe 0x392F20 | gfl::grp::g3d::Camera::vfn_17 |
| 18 | exe 0x315DBC | gfl::grp::g3d::Camera::vfn_18 |
| 19 | exe 0x4CB69C | gfl::grp::g3d::Camera::vfn_19 |
| 20 | exe 0x393F18 | gfl::grp::g3d::Camera::vfn_20 |
| 21 | exe 0x4CB5E4 | gfl::grp::g3d::Camera::vfn_21 |

### `gfl::grp::g3d::StereoCamera` — vtable 0x005DD8AC

| slot | adresse | nom |
|---|---|---|
| 0 | exe 0x3783D0 | gfl::grp::g3d::StereoCamera::~StereoCamera |
| 1 | exe 0x37837C | gfl::grp::g3d::StereoCamera::vfn_1 |
| 2 | exe 0x3782E4 | gfl::grp::g3d::StereoCamera::vfn_2 |
| 3 | exe 0x39FD98 | gfl::grp::g3d::StereoCamera::vfn_3 |
| 4 | exe 0x378210 | gfl::grp::g3d::StereoCamera::vfn_4 |
| 5 | exe 0x39FD40 | gfl::grp::g3d::StereoCamera::vfn_5 |
| 6 | exe 0x4CEC3C | gfl::grp::g3d::StereoCamera::vfn_6 |
| 7 | exe 0x39FD3C | gfl::grp::g3d::StereoCamera::vfn_7 |
| 8 | exe 0x4CECA0 | gfl::grp::g3d::StereoCamera::vfn_8 |
| 9 | exe 0x4C9884 | gfl::grp::g3d::StereoCamera::vfn_9 |
| 10 | exe 0x4CEC50 | gfl::grp::g3d::StereoCamera::vfn_10 |
| 11 | exe 0x377F38 | gfl::grp::g3d::StereoCamera::vfn_11 |
| 12 | exe 0x377BA8 | gfl::grp::g3d::StereoCamera::vfn_12 |
| 13 | exe 0x393250 | gfl::grp::g3d::StereoCamera::vfn_13 |
| 14 | exe 0x3932A4 | gfl::grp::g3d::StereoCamera::vfn_14 |
| 15 | exe 0x393D3C | gfl::grp::g3d::StereoCamera::vfn_15 |
| 16 | exe 0x31518C | gfl::grp::g3d::StereoCamera::vfn_16 |
| 17 | exe 0x392F20 | gfl::grp::g3d::StereoCamera::vfn_17 |
| 18 | exe 0x37797C | gfl::grp::g3d::StereoCamera::vfn_18 |
| 19 | exe 0x4CB69C | gfl::grp::g3d::StereoCamera::vfn_19 |
| 20 | exe 0x393F18 | gfl::grp::g3d::StereoCamera::vfn_20 |
| 21 | exe 0x4C980C | gfl::grp::g3d::StereoCamera::vfn_21 |
| 22 | exe 0x377F7C | gfl::grp::g3d::StereoCamera::vfn_22 |
| 23 | exe 0x377BC8 | gfl::grp::g3d::StereoCamera::vfn_23 |
| 24 | exe 0x377C74 | gfl::grp::g3d::StereoCamera::vfn_24 |
| 25 | exe 0x377E1C | gfl::grp::g3d::StereoCamera::vfn_25 |
| 26 | exe 0x377850 | gfl::grp::g3d::StereoCamera::vfn_26 |

## Combat

### `btl::BattleMainProc` — vtable DllBattle+0xE55AC

| slot | adresse | nom |
|---|---|---|
| 0 | DllBattle 0x3410C | btl::BattleMainProc::~BattleMainProc |
| 1 | DllBattle 0x340D4 | btl::BattleMainProc::vfn_1 |
| 2 | DllBattle 0x33F40 | btl::BattleMainProc::vfn_2 |
| 3 | DllBattle 0x33D54 | btl::BattleMainProc::vfn_3 |
| 4 | DllBattle 0x33F28 | btl::BattleMainProc::vfn_4 |
| 5 | DllBattle 0x33DF8 | btl::BattleMainProc::vfn_5 |
| 6 | DllBattle 0xD1C38 | btl::BattleMainProc::vfn_6 |
| 7 | exe 0x1E7BF0 | btl::BattleMainProc::vfn_7 |
| 8 | exe 0x1E7BE0 | btl::BattleMainProc::vfn_8 |

### `btl::BattleViewSystem` — vtable DllBattle+0xE57BC

| slot | adresse | nom |
|---|---|---|
| 0 | DllBattle 0xD0674 | btl::BattleViewSystem::~BattleViewSystem |
| 1 | DllBattle 0xD0670 | btl::BattleViewSystem::vfn_1 |
| 2 | DllBattle 0xD067C | btl::BattleViewSystem::vfn_2 |
| 3 | DllBattle 0xD0678 | btl::BattleViewSystem::vfn_3 |
| 4 | DllBattle 0xD0684 | btl::BattleViewSystem::vfn_4 |
| 5 | DllBattle 0xD0680 | btl::BattleViewSystem::vfn_5 |
| 6 | DllBattle 0xD066C | btl::BattleViewSystem::vfn_6 |
| 7 | DllBattle 0x3FD4C | btl::BattleViewSystem::vfn_7 |
| 8 | DllBattle 0x4C9F8 | btl::BattleViewSystem::vfn_8 |
| 9 | DllBattle 0x4C974 | btl::BattleViewSystem::vfn_9 |
| 10 | DllBattle 0x38820 | btl::BattleViewSystem::vfn_10 |
| 11 | DllBattle 0x4A688 | btl::BattleViewSystem::vfn_11 |
| 12 | DllBattle 0x3AD38 | btl::BattleViewSystem::vfn_12 |
| 13 | DllBattle 0x49144 | btl::BattleViewSystem::vfn_13 |
| 14 | DllBattle 0x3AF80 | btl::BattleViewSystem::vfn_14 |
| 15 | DllBattle 0x39934 | btl::BattleViewSystem::vfn_15 |
| 16 | DllBattle 0xD2524 | btl::BattleViewSystem::vfn_16 |
| 17 | DllBattle 0x5C2BC | btl::BattleViewSystem::vfn_17 |
| 18 | DllBattle 0xD2708 | btl::BattleViewSystem::vfn_18 |
| 19 | DllBattle 0xD2678 | btl::BattleViewSystem::vfn_19 |
| 20 | DllBattle 0xD25BC | btl::BattleViewSystem::vfn_20 |
| 21 | DllBattle 0x3AE18 | btl::BattleViewSystem::vfn_21 |
| 22 | DllBattle 0xD0A9C | btl::BattleViewSystem::vfn_22 |
| 23 | DllBattle 0xD2644 | btl::BattleViewSystem::vfn_23 |
| 24 | DllBattle 0xD0A24 | btl::BattleViewSystem::vfn_24 |
| 25 | DllBattle 0xD185C | btl::BattleViewSystem::vfn_25 |
| 26 | DllBattle 0xD23B0 | btl::BattleViewSystem::vfn_26 |
| 27 | DllBattle 0xD238C | btl::BattleViewSystem::vfn_27 |
| 28 | DllBattle 0xD23E4 | btl::BattleViewSystem::vfn_28 |
| 29 | DllBattle 0xD2438 | btl::BattleViewSystem::vfn_29 |
| 30 | DllBattle 0xD2470 | btl::BattleViewSystem::vfn_30 |
| 31 | DllBattle 0xD0850 | btl::BattleViewSystem::vfn_31 |
| 32 | DllBattle 0xD1758 | btl::BattleViewSystem::vfn_32 |
| 33 | DllBattle 0xD0D2C | btl::BattleViewSystem::vfn_33 |
| 34 | DllBattle 0xD23C4 | btl::BattleViewSystem::vfn_34 |
| 35 | DllBattle 0xD26D4 | btl::BattleViewSystem::vfn_35 |
| 36 | DllBattle 0xD26A0 | btl::BattleViewSystem::vfn_36 |
| 37 | DllBattle 0xD2550 | btl::BattleViewSystem::vfn_37 |
| 38 | DllBattle 0xD2758 | btl::BattleViewSystem::vfn_38 |
| 39 | DllBattle 0xD245C | btl::BattleViewSystem::vfn_39 |
| 40 | DllBattle 0xD2490 | btl::BattleViewSystem::vfn_40 |
| 41 | DllBattle 0xD183C | btl::BattleViewSystem::vfn_41 |
| 42 | DllBattle 0xD2384 | btl::BattleViewSystem::vfn_42 |
| 43 | DllBattle 0xD272C | btl::BattleViewSystem::vfn_43 |
| 44 | DllBattle 0xD27D0 | btl::BattleViewSystem::vfn_44 |
| 45 | DllBattle 0xD16C8 | btl::BattleViewSystem::vfn_45 |
| 46 | DllBattle 0xD27A4 | btl::BattleViewSystem::vfn_46 |
| 47 | DllBattle 0xD244C | btl::BattleViewSystem::vfn_47 |
| 48 | DllBattle 0xD0D98 | btl::BattleViewSystem::vfn_48 |
| 49 | DllBattle 0xD0DE0 | btl::BattleViewSystem::vfn_49 |
| 50 | DllBattle 0xD09BC | btl::BattleViewSystem::vfn_50 |
| 51 | DllBattle 0xD25A8 | btl::BattleViewSystem::vfn_51 |
| 52 | DllBattle 0xD24D4 | btl::BattleViewSystem::vfn_52 |
| 53 | DllBattle 0xD2594 | btl::BattleViewSystem::vfn_53 |
| 54 | DllBattle 0xD24B4 | btl::BattleViewSystem::vfn_54 |
| 55 | DllBattle 0xD24C8 | btl::BattleViewSystem::vfn_55 |
| 56 | DllBattle 0xD2518 | btl::BattleViewSystem::vfn_56 |
| 57 | DllBattle 0xD263C | btl::BattleViewSystem::vfn_57 |
| 58 | DllBattle 0x3DA68 | btl::BattleViewSystem::vfn_58 |
| 59 | DllBattle 0x3AD8C | btl::BattleViewSystem::vfn_59 |
| 60 | DllBattle 0x3C5EC | btl::BattleViewSystem::vfn_60 |
| 61 | DllBattle 0x3ADA4 | btl::BattleViewSystem::vfn_61 |
| 62 | DllBattle 0xD2790 | btl::BattleViewSystem::vfn_62 |
| 63 | DllBattle 0x3F228 | btl::BattleViewSystem::vfn_63 |
| 64 | DllBattle 0x3FBBC | btl::BattleViewSystem::vfn_64 |
| 65 | DllBattle 0x46FB0 | btl::BattleViewSystem::vfn_65 |
| 66 | DllBattle 0x48588 | btl::BattleViewSystem::vfn_66 |
| 67 | DllBattle 0x4862C | btl::BattleViewSystem::vfn_67 |
| 68 | DllBattle 0x46FC8 | btl::BattleViewSystem::vfn_68 |
| 69 | DllBattle 0x46FEC | btl::BattleViewSystem::vfn_69 |
| 70 | DllBattle 0x47794 | btl::BattleViewSystem::vfn_70 |
| 71 | DllBattle 0xD09E0 | btl::BattleViewSystem::vfn_71 |
| 72 | DllBattle 0x3AD44 | btl::BattleViewSystem::vfn_72 |
| 73 | DllBattle 0xD0D84 | btl::BattleViewSystem::vfn_73 |
| 74 | DllBattle 0xD0A38 | btl::BattleViewSystem::vfn_74 |
| 75 | DllBattle 0x3A8FC | btl::BattleViewSystem::vfn_75 |
| 76 | DllBattle 0x5F3F0 | btl::BattleViewSystem::vfn_76 |
| 77 | DllBattle 0x3F4E8 | btl::BattleViewSystem::vfn_77 |
| 78 | DllBattle 0x3E878 | btl::BattleViewSystem::vfn_78 |
| 79 | DllBattle 0x3C4E8 | btl::BattleViewSystem::vfn_79 |
| 80 | DllBattle 0x3CD30 | btl::BattleViewSystem::vfn_80 |
| 81 | DllBattle 0xD24AC | btl::BattleViewSystem::vfn_81 |
| 82 | DllBattle 0x78AE0 | btl::BattleViewSystem::vfn_82 |
| 83 | DllBattle 0x4EEFC | btl::BattleViewSystem::vfn_83 |
| 84 | DllBattle 0xD0CBC | btl::BattleViewSystem::vfn_84 |
| 85 | DllBattle 0x40474 | btl::BattleViewSystem::vfn_85 |
| 86 | DllBattle 0x3CCF4 | btl::BattleViewSystem::vfn_86 |
| 87 | DllBattle 0x3F0F4 | btl::BattleViewSystem::vfn_87 |
| 88 | DllBattle 0x3CCFC | btl::BattleViewSystem::vfn_88 |
| 89 | DllBattle 0x3A9E4 | btl::BattleViewSystem::vfn_89 |
| 90 | DllBattle 0xD23A8 | btl::BattleViewSystem::vfn_90 |
| 91 | DllBattle 0xD24A4 | btl::BattleViewSystem::vfn_91 |
| 92 | DllBattle 0xD27FC | btl::BattleViewSystem::vfn_92 |
| 93 | DllBattle 0x47010 | btl::BattleViewSystem::vfn_93 |
| 94 | DllBattle 0x64B0C | btl::BattleViewSystem::vfn_94 |
| 95 | DllBattle 0x5CD74 | btl::BattleViewSystem::vfn_95 |
| 96 | DllBattle 0x3AE28 | btl::BattleViewSystem::vfn_96 |
| 97 | DllBattle 0x47834 | btl::BattleViewSystem::vfn_97 |
| 98 | DllBattle 0x45B64 | btl::BattleViewSystem::vfn_98 |
| 99 | DllBattle 0x40A34 | btl::BattleViewSystem::vfn_99 |
| 100 | DllBattle 0x47D24 | btl::BattleViewSystem::vfn_100 |
| 101 | DllBattle 0x41EC0 | btl::BattleViewSystem::vfn_101 |

### `btl::app::BattleParameterAccessor` — vtable DllBattle+0xE5DF0

| slot | adresse | nom |
|---|---|---|
| 0 | DllBattle 0xD2CC4 | btl::app::BattleParameterAccessor::~BattleParameterAccessor |
| 1 | DllBattle 0xD2C00 | btl::app::BattleParameterAccessor::vfn_1 |
| 2 | DllBattle 0xD2C78 | btl::app::BattleParameterAccessor::vfn_2 |
| 3 | DllBattle 0xD2C38 | btl::app::BattleParameterAccessor::vfn_3 |
| 4 | DllBattle 0xD2CB4 | btl::app::BattleParameterAccessor::vfn_4 |
| 5 | DllBattle 0xD2C88 | btl::app::BattleParameterAccessor::vfn_5 |
| 6 | DllBattle 0xD2CD4 | btl::app::BattleParameterAccessor::vfn_6 |
| 7 | DllBattle 0xD2CE4 | btl::app::BattleParameterAccessor::vfn_7 |
| 8 | DllBattle 0xD2C94 | btl::app::BattleParameterAccessor::vfn_8 |
| 9 | DllBattle 0x9FBF0 | btl::app::BattleParameterAccessor::vfn_9 |
| 10 | DllBattle 0x9FBE0 | btl::app::BattleParameterAccessor::vfn_10 |
| 11 | DllBattle 0xD2C48 | btl::app::BattleParameterAccessor::vfn_11 |
| 12 | DllBattle 0x9FC00 | btl::app::BattleParameterAccessor::vfn_12 |
| 13 | DllBattle 0xD2BF0 | btl::app::BattleParameterAccessor::vfn_13 |
| 14 | DllBattle 0xD2CA4 | btl::app::BattleParameterAccessor::vfn_14 |
| 15 | DllBattle 0xD2C58 | btl::app::BattleParameterAccessor::vfn_15 |
| 16 | DllBattle 0xD2C10 | btl::app::BattleParameterAccessor::vfn_16 |
| 17 | DllBattle 0x9FC28 | btl::app::BattleParameterAccessor::vfn_17 |
| 18 | DllBattle 0x9FC24 | btl::app::BattleParameterAccessor::vfn_18 |

### `btl::BtlvModelTrainer` — vtable DllBattle+0xE595C

| slot | adresse | nom |
|---|---|---|
| 0 | DllBattle 0x4CB78 | btl::BtlvModelTrainer::~BtlvModelTrainer |
| 1 | DllBattle 0x4CB74 | btl::BtlvModelTrainer::vfn_1 |
| 2 | DllBattle 0xD0870 | btl::BtlvModelTrainer::vfn_2 |
| 3 | DllBattle 0x12E64 | btl::BtlvModelTrainer::vfn_3 |
| 4 | DllBattle 0x12E7C | btl::BtlvModelTrainer::vfn_4 |
| 5 | DllBattle 0xD0898 | btl::BtlvModelTrainer::vfn_5 |
| 6 | DllBattle 0x13540 | btl::BtlvModelTrainer::vfn_6 |
| 7 | DllBattle 0x13558 | btl::BtlvModelTrainer::vfn_7 |
| 8 | DllBattle 0xD0878 | btl::BtlvModelTrainer::vfn_8 |
| 9 | DllBattle 0x13478 | btl::BtlvModelTrainer::vfn_9 |
| 10 | DllBattle 0x13460 | btl::BtlvModelTrainer::vfn_10 |
| 11 | DllBattle 0x13490 | btl::BtlvModelTrainer::vfn_11 |
| 12 | DllBattle 0x134E0 | btl::BtlvModelTrainer::vfn_12 |
| 13 | DllBattle 0x134A4 | btl::BtlvModelTrainer::vfn_13 |
| 14 | DllBattle 0x13510 | btl::BtlvModelTrainer::vfn_14 |
| 15 | DllBattle 0x1321C | btl::BtlvModelTrainer::vfn_15 |
| 16 | DllBattle 0x1323C | btl::BtlvModelTrainer::vfn_16 |
| 17 | DllBattle 0x13224 | btl::BtlvModelTrainer::vfn_17 |
| 18 | DllBattle 0x12E90 | btl::BtlvModelTrainer::vfn_18 |
| 19 | DllBattle 0xD08A0 | btl::BtlvModelTrainer::vfn_19 |
| 20 | DllBattle 0xD0860 | btl::BtlvModelTrainer::vfn_20 |
| 21 | DllBattle 0x13584 | btl::BtlvModelTrainer::vfn_21 |
| 22 | DllBattle 0x1356C | btl::BtlvModelTrainer::vfn_22 |
| 23 | DllBattle 0x12E3C | btl::BtlvModelTrainer::vfn_23 |
| 24 | DllBattle 0x13274 | btl::BtlvModelTrainer::vfn_24 |
| 25 | DllBattle 0x13290 | btl::BtlvModelTrainer::vfn_25 |
| 26 | DllBattle 0x132B4 | btl::BtlvModelTrainer::vfn_26 |
| 27 | DllBattle 0x1334C | btl::BtlvModelTrainer::vfn_27 |
| 28 | DllBattle 0x13434 | btl::BtlvModelTrainer::vfn_28 |
| 29 | DllBattle 0x130D4 | btl::BtlvModelTrainer::vfn_29 |
| 30 | DllBattle 0x1345C | btl::BtlvModelTrainer::vfn_30 |
| 31 | DllBattle 0xD0868 | btl::BtlvModelTrainer::vfn_31 |
| 32 | DllBattle 0x4CA78 | btl::BtlvModelTrainer::vfn_32 |
| 33 | DllBattle 0xD0890 | btl::BtlvModelTrainer::vfn_33 |
| 34 | DllBattle 0x13538 | btl::BtlvModelTrainer::vfn_34 |
| 35 | DllBattle 0xD0888 | btl::BtlvModelTrainer::vfn_35 |
| 36 | DllBattle 0x12E5C | btl::BtlvModelTrainer::vfn_36 |
| 37 | DllBattle 0x13450 | btl::BtlvModelTrainer::vfn_37 |
| 38 | DllBattle 0xD0880 | btl::BtlvModelTrainer::vfn_38 |
| 39 | DllBattle 0x4CB08 | btl::BtlvModelTrainer::vfn_39 |
| 40 | DllBattle 0x4CAB0 | btl::BtlvModelTrainer::vfn_40 |
| 41 | DllBattle 0x1335C | btl::BtlvModelTrainer::vfn_41 |
| 42 | DllBattle 0x1314C | btl::BtlvModelTrainer::vfn_42 |
| 43 | DllBattle 0x132CC | btl::BtlvModelTrainer::vfn_43 |
| 44 | DllBattle 0x131D4 | btl::BtlvModelTrainer::vfn_44 |
| 45 | DllBattle 0x13254 | btl::BtlvModelTrainer::vfn_45 |
| 46 | DllBattle 0x12EEC | btl::BtlvModelTrainer::vfn_46 |
| 47 | DllBattle 0x12E54 | btl::BtlvModelTrainer::vfn_47 |
