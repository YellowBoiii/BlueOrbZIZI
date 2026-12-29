# Carte des fonctions — spectate (co-op)

Preuves : VÉRIFIÉ-live = observé dans le jeu qui tourne (Omega Ruby, sauvegarde de test) ; VÉRIFIÉ-code = lu dans les sources ; DÉDUIT = non testé.

## Jeu (ORAS)

| Adresse / offset | Nom donné | Rôle | Preuve |
|---|---|---|---|
| `0x006F3000` | `ORAS_OVERLAY_BASE` | emplacement où le titre charge les gros modules (DllField, DllBattle, DllPokeList…), un seul à la fois | VÉRIFIÉ-live (zakuro.log : « DllBattle runs at 0x006F3000 » au début d'un combat, « DllField » au retour) |
| `*(0x006F3084)` → chaîne | `overlay_module_name` | pointeur vers le nom du module CRO chargé (`"DllBattle"` en combat) | VÉRIFIÉ-live (dump : `+0x84 = 0x007DA000`, chaîne « DllBattle » à cette adresse) |
| `0x08C69214` | `ORAS_BATTLE_MAIN_PROCESS` | ancienne adresse supposée du processus de combat | **FAUX sur ce build** : 36 mots à 0 en plein combat (VÉRIFIÉ-live). `is_battle_active()` ne pouvait donc jamais renvoyer vrai |
| `GameManager` (slot `0x62F7C4`) | — | invalide pendant un combat (DllField est déchargé) : `diag=GM:no`, `party=0` | VÉRIFIÉ-live |
| `team_ptr` (ex. `0x08CF71F0`) | `local_team` | équipe locale (DataManager+0x14), mémorisée dans `last_team_ptr` | VÉRIFIÉ-live |
| `0x08C6A738` (trouvé via `+0x4C == team_ptr`) | — | **C'était le DataManager, PAS la config de combat** (correction de l'agent battlefinder) | VÉRIFIÉ-live |
| `btl::BattleMainProc` (vptr `0x007D85AC`, ex. objet `0x08C65224`) | `battle_proc` | n'existe qu'en combat ; trouvé par scan du tas du mot `0x7D85AC` (le littéral dans le code est écarté par la vérification de vtable) | VÉRIFIÉ-live (3 combats) |
| `proc+0x38` | `battle_params_ptr` | pointe sur `EventBattleCall+0x30` | VÉRIFIÉ-live |
| `field::EventBattleCall` (vptr `0x005DED9C`) = `*(proc+0x38) - 0x30` | `battle_call` | paramètres du combat | VÉRIFIÉ-live |
| `battle_call+0x30`, `+0x5C` (u32) | `is_trainer` | 0/0 = sauvage, 1/1 = dresseur | VÉRIFIÉ-live : sauvage herbe R110, sauvage pêche R102, dresseur Calvin R102 |
| `battle_call+0x38` octet 2 ; `+0x60` | `terrain` | herbe : `0x01` / `2` (Route 110) ; pêche : `0x0C` / `4` (Route 102) ; dresseur : `0x5A` / `0x1D` | herbe+pêche VÉRIFIÉ-live (1 échantillon chacun, sens exact DÉDUIT) |

## Code BlueOrb

| Fonction | Fichier | Rôle |
|---|---|---|
| `battle_module_active` (nouveau) | zakuro_coop.rs | `in_battle` fiable : le module chargé en `0x6F3000` s'appelle `DllBattle` |
| `is_battle_active` | zakuro_coop.rs | ancienne détection (`cfg+0x4C == team`) ; gardée en secours mais morte sur ce build |
| `last_team_ptr` | zakuro_coop.rs | mémorise l'équipe locale (secours de `is_battle_active`) |
| `find_battle_proc` / `spectate_battle_kind` / `read_battle_kind` | zakuro_coop_spectate.rs | scan du tas (~25 ms, une fois par combat) → `BattleMainProc` → `EventBattleCall` → sauvage / dresseur / herbe / pêche |
| `spectate_tick` | zakuro_coop_spectate.rs | annonce `BattleInfo`, expire les spectateurs, keep-alive côté spectateur |
| `spectate_capture` | zakuro_coop_spectate.rs | `System::read_screen(Top)` (400x240, toutes les 33 ms) et `Bottom` (320x240, ≤ toutes les 66 ms), UNIQUEMENT si un spectateur existe ; image identique (hash) ⇒ renvoyée 1×/s ; l'encodage JPEG part sur un thread dédié (`sync_channel(3)` + `try_send` : image perdue plutôt que file d'attente) |
| `encode_frame` / `decode_frame` | zakuro_coop_spectate.rs | résolution native (400x240 / 320x240) + JPEG qualité adaptative 35–82 (`QualityController` : lag = seq − ack ; ≥ 9 baisse, ≤ 1 monte, ≥ 18 abandonne l'image) ; décodage validé sur un thread dédié qui ne garde que l'image la plus récente |
| `spectate_event` | zakuro_coop_spectate.rs | `BattleInfo`, `SpectateRequest`, `SpectateFrame` |
| `draw_spectate` | zakuro_coop_spectate.rs | pop-up « Regarder / Ignorer » + fenêtre « Combat de <pseudo> » |
| `Connection::send_coop` / `drain_coop` | room.rs | relais TCP (diffusion, filtrage par `to`), message max 64 Ko |
| `CoopEvent::{BattleInfo,SpectateRequest,SpectateFrame}` | room.rs (`patch_spectate`) | `VERSION` 2→3 |
| `layout_screens` / `paint_screens` | zakuro_coop_spectate.rs | haut + bas empilés ou côte à côte selon la taille de la fenêtre ; vue plein écran (bouton « ⛶ Plein écran », Échap pour quitter) |
| `EncoderThread` / `DecoderThread` | zakuro_coop_spectate.rs | ni l'encodage ni le décodage ne tournent sur le thread d'émulation |

## Mesures v2 (deux instances sur le même PC, VÉRIFIÉ-live)
- Émulation du combattant pendant le streaming : 59,8 / 59,7 fps (référence sans spectateur : 59,8 / 59,7) → aucun ralentissement mesurable.
- Reçu côté spectateur : ≈ 28 images/s (haut) + écran tactile, ≈ 0,95–1,1 Mo/s, latence 20–47 ms (même machine), rtt 17–30 ms, 0 image abandonnée, qualité côté combattant 82.
- Émis côté combattant : ≈ 40 img/s toutes surfaces confondues.
