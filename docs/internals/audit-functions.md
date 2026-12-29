# Carte des fonctions co-op (agent audit)

Preuve : VÉRIFIÉ-live = observé dans le jeu qui tourne (2 instances) ; VÉRIFIÉ-code = lu dans le source ; DÉDUIT = hypothèse.
Les noms sont **donnés par nous** (le jeu n'a pas de symboles), sauf les classes RTTI (docs/internals/symbols).

## Combat (ORAS) — ce qui a été établi en jeu réel
| Objet / champ | Valeur | Rôle | Preuve |
|---|---|---|---|
| `ORAS_BATTLE_MAIN_PROCESS` 0x08C69214 (+0x38 / +0x3C) | **0** pendant un combat | ANCIENNE hypothèse du code : FAUSSE (adresse de tas, ne désigne pas `battle::Process`). `is_battle_active()` ne renvoyait jamais vrai | VÉRIFIÉ-live |
| « cfg » trouvé par `cfg+0x4C == team` (0x08C6A738) | = **DataManager** (DM+0x14 = équipe) | l'ancien `apply_double_battle_format` y écrivait : supprimé | VÉRIFIÉ-live (scan du tas : seule référence à l'équipe = DM+0x14) |
| `field::EventBattleCall` (vtable exe 0x005DED9C) | ex. 0x08803BA4 (même adresse à chaque combat dans mes runs) | l'événement qui porte tout combat ; il embarque les paramètres | VÉRIFIÉ-live |
| chemin pour le trouver | `GM+0x18` (EventManager) -> `[EM+0]` -> nœud (vptr 0x5DECB4, +4 = événement) | `find_battle_call()` : parcours borné (4 niveaux, 48 ptr) | VÉRIFIÉ-live |
| `ev+0x7C / +0x80 / +0x84 / +0x88` | parties : joueur, ennemi, partenaire, ennemi 2 | **copies** de l'équipe (la vraie équipe n'est référencée par personne) ; +0x18 de chaque partie = nombre | VÉRIFIÉ-live |
| `ev+0x30` | mot de format : 0 = simple sauvage, **0x100 = DOUBLE**, 0x400 = horde (5 ennemis), 1 = dresseur (selon battlefinder) | écrire 0x100 (si 0) fait démarrer un vrai 2v2 | VÉRIFIÉ-live (écran : Tropius + Bianca du partenaire vs 2 Minun) |
| `ev+0x5C` | nombre d'ennemis - 1 en horde (0 sinon) | non nécessaire pour le double | VÉRIFIÉ-live (horde) |
| `ev+0x8C` / `+0x90..0x9C` | données dresseur : joueur / (partenaire, ennemis) ; 0 en sauvage | test « sauvage » conservateur | VÉRIFIÉ-live (sauvage) ; DÉDUIT pour dresseur |
| Pendant un combat | `GM+0x48` (MapManager) = 0 -> la validation GM échoue ; `EM[0]` != 0 donc `is_event_or_cutscene_active` valait vrai | `battle_gm_fallback()` + `in_cutscene = event actif ET pas de combat` | VÉRIFIÉ-live |
| DllBattle | chargé en 0x006F3000 pendant le combat | | VÉRIFIÉ-live (log) |

## Fonctions Rust
| Fonction | Fichier | Rôle |
|---|---|---|
| `find_battle_call`, `battle_gm_fallback` | zakuro_coop.rs | détection de combat sans passer par le MapManager |
| `apply_double_battle_format(mem, ev)` | zakuro_coop.rs | duplique le foe sauvage (partie ennemie) et écrit `ev+0x30 = 0x100` ; **n'écrit plus jamais dans le DataManager** |
| `social::eligible_battle_event` | zakuro_coop_social.rs | gardes : solo / dresseur / multi / scripté (`recent_scripted`) |
| `social::try_coop_battle_with_ally` | zakuro_coop_social.rs | écrit le Pokémon du partenaire dans la **copie** de l'équipe du combat (2e position), puis double ; mémorise l'état de la VRAIE équipe |
| `social::restore_party(.., strict)` | zakuro_coop_social.rs | annule l'allié dans la vraie équipe si le jeu a recopié la partie de combat ; slot cible d'abord, phase de garde stricte (deux Pokémon identiques) |
| `CoopRuntime::tick` | zakuro_coop.rs | lissage de la position distante : vitesse mesurée entre paquets, extrapolation <= 120 ms, snap > 60 u ou changement de zone |
| `patch_audit` | enhancer.rs | room.rs : timeout d'écriture 3 s côté serveur (un membre gelé ne bloque plus le salon) |

---

## Addendum (3ᵉ passage) — résultats vérifiés en jeu

### Double combat contre DRESSEUR (VERIFIED-IN-GAME, Youngster Calvin, route 102)
- Le crash du 0x101 venait d'un **second slot de dresseur ennemi vide** : `ev+0xA0` = données du dresseur ennemi,
  `ev+0xA4` = second dresseur (0 en simple). Avec `ev+0x30 = 0x101` et `ev+0xA4 == 0` le jeu branche sur 0x00000000 à l'intro.
- Solution : écrire `ev+0xA4 = [ev+0xA0]` (le même dresseur occupe les deux positions) **puis** `ev+0x30 |= 0x100`.
  Résultat : Bianca + Tropius contre Linoone + Swellow, tours joués, victoire, retour à l'overworld sans crash.
  Avec l'allié injecté (Bianca de Nina dans la copie du groupe) : idem, 2v2 puis groupe réel intact.
- Fonctions : `zakuro_coop::apply_double_battle_format` (branche dresseur), `zakuro_coop_social::eligible_battle_event`
  (`trainer_ok` : ≥2 Pokémon ennemis, +0xA0 heap, +0xA4 == 0, format == 1 ; la garde « cutscene récente » ne s'applique pas aux dresseurs,
  car un combat de dresseur est toujours lancé par script).
- NON vérifié : dresseurs d'histoire (rival, champions d'arène, boss Magma/Aqua), dresseurs à 1 seul Pokémon (refusés), combats multi natifs.
- Champs wild/trainer comparés (wild_ev.bin / trainer_ev.bin) : +0x1C 0x101/0, +0x28 0x101/1, +0x30 0/1, +0x38 01010101/015A0101, +0x50 270.0/90.0,
  +0x5C 0/1, +0x60 2/0x1D, +0x68 1/0, +0x6C/+0x70 ids de décor, +0x7C/+0x80 parties, +0xA0 trainer, +0xD8 0x12/0x10012. Seuls +0x30 et +0xA4 sont nécessaires pour un double.

### Capture et défaite en double (VERIFIED-IN-GAME)
- Capture : une Master Ball est refusée tant que deux ennemis sont en jeu ; après KO d'un adversaire le lancer fonctionne, le Pokémon est ajouté
  à l'équipe réelle (party 2 → 3), les octets des slots d'origine sont identiques (hors slot 0 : checksum + 1 octet réécrits par le jeu),
  l'allié n'est pas dans l'équipe réelle.
- Défaite (whiteout, les deux Pokémon à 1 PV, adversaires Electrike) : le jeu recopie la copie de combat (avec l'allié) dans le slot 1 réel
  au moment du soin au Centre : AVANT correctif le Pokémon d'origine du slot 1 était perdu (remplacé par l'allié).
  Correctif : garde de restauration 10 s → 120 s (`RESTORE_GUARD`) + `restore_party` soigne l'original (PV max, statut 0) si tous les autres
  slots sont pleins alors qu'ils ne l'étaient pas avant (`others_full_before`, `healed_extra`). APRÈS : slot 1 octet pour octet identique à l'original,
  356/356 ; sauvegarde en jeu écrite et rechargée : party=2, slot 1 = Tropius 356/356.
- Limite : les PP de l'original ne sont pas remis à fond (le Centre le ferait) — seule la vie et le statut le sont.

### Échange : annulation
- Échange dont le commit échoue côté B (octet du core corrompu volontairement) : B affiche « Échange annulé : le Pokémon proposé n'est plus à sa place »,
  A reçoit « Bob a annulé l'échange », aucun des deux groupes n'est modifié. (VERIFIED-IN-GAME)
- Le revert APRÈS commit (côté qui a déjà échangé) n'a pas pu être déclenché en jeu (A n'avait pas encore commit) : unit-test seulement.

### UI
- La bannière « X vous propose un combat ! » dupliquait la carte Accepter/Refuser : bannière supprimée, carte seule (capture B, `banner=None`).
- Ctrl+4 : VERIFIED-IN-GAME avec `keybd_event` (Ctrl↓ 4↓ 4↑ Ctrl↑) après `AttachThreadInput` + `SetForegroundWindow` ; la fenêtre « Multiplayer & Co-op » s'ouvre (et se referme au 2ᵉ appui).
- Sens inverse (B hôte, A invité) : demande de combat → accept → double 2v2 (2 Voltorb vs 2 Bianca) → échange → capture → whiteout : tous OK.
