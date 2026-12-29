# Co-op à 4 joueurs — carte des fonctions (agent « four », base v9)

Salon : 4 joueurs max (toi + 3 partenaires). Marqueur `BLUEORB_FOUR_V1`.

| Quoi | Où | Avant → Après |
|---|---|---|
| Capacité du salon | `patch_four` → `zakuro/src/lib.rs` `Server::start(..)` | 16 → 4 ; un 5e est refusé par le serveur : « the room turned you away, the room is full » |
| Routage des évènements ciblés | `patch_four` → `zakuro-core/src/room.rs` `coop_target` + bras `ToRoom::Coop` | diffusion à tous, filtrée à la réception → envoyé au seul destinataire (`Request*`, `Trade*`, `AllyBattle`, `GhostMesh*`, `Spectate*`, `Battle2`, `Pvp`, `LinkTrade`) |
| Fantômes 3D | `zakuro_ghost.rs` (GPU) | un `Remote` → `remotes: [Remote; MAX_GHOSTS=3]`, une API par `slot` ; `Replay.classic` est un `Vec` (un draw par partenaire) |
| Choix des fantômes | `zakuro_coop_ghost.rs` `plan_slots`, `replan` | 1 pair → les 3 plus proches de la zone locale avec une pose vivante ; un pair qui part libère son emplacement |
| Dégradation | `Governor` (`GHOST_BUDGET_MS = 4`, fenêtre 120 images) | si le coût mesuré (hook `Gpu::draw` → `ghost::add_cost`) dépasse le budget, on retire le plus loin ; jamais d'arrêt du jeu ; retour du partenaire après 20 s sous le tiers du budget. `pin_limit(n)` fixe la limite (mesures) |
| Maillages étrangers | `zakuro_ghost_mesh.rs` | 16 → 32 blocs (`MAX_DRAWS`), `FAKE_END` 0x1C00_0000 ; un bloc que plus aucun partenaire à l'écran n'utilise est recyclé |
| Fenêtre F4 | `zakuro_coop.rs::draw_multiplayer_window` | liste → une carte par membre (TP / Échange / Combat / Make Chef) ; boutons qui passent à la ligne ; demandes du membre sous sa carte |
| Demandes pendant une session | `zakuro_coop_social.rs` bras `CoopEvent::Request` | refus immédiat si échange / PvP en cours |

Combat : voir `zakuro_coop_battle.rs` (v9) — un combat double n'a qu'UN allié ; avec 2+ partenaires éligibles chacun reçoit une carte, le premier qui accepte gagne. Non modifié par four.

Mesures (3 instances + client de salon simulé, Omega Ruby, zone 33) : coût des draws de fantômes 0,1–0,3 ms/image, 17 / 34 / 47 draws par image pour 1 / 2 / 3 fantômes (59,6 images/s plafonnées dans les trois cas).
