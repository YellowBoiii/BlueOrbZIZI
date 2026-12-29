# Échange en liaison dans la scène du jeu (BLUEORB_LINKTRADE_V1)

Rubis Oméga EUR v1.4. [LIVE] = observé en jeu à deux instances, [STAT] = lu dans le désassemblage.
Code : `zakuro_coop_trade.rs` ; routines invitées : `tools/trade_blob.py` (1212 octets d'ARM).

## 1. `field::EventPssProclink` : l'enchaînement natif [LIVE]
Taille 0xAD0, constructeur 0x3E489C(mém, tas), vtable 0x5DEF54, `update` = slot 4 = 0x3E27D0.

| champ | sens |
|---|---|
| +0x20 / +0x21 | sous-écran initial / courant : 1 liste d'échange, 4 animation, 5 évolution |
| +0x2C | étape : 2 ferme le terrain, 4..0x17 session console, 0x18 lance, 0x19/0x1A attend, 0x1B..0x2E ferme la session, 3 retour au terrain |
| +0x31 | 1 = ne plus tester l'erreur réseau |
| +0x94 | arguments de la liste (0x4C octets) : +0 résultat, +4 « on revient d'une animation », +5 validation Internet |
| +0xE0 / +0x100 | arguments de l'animation / de l'évolution |
| +0x134 | objet de session PSS (remplacé par un objet vide) |
| +0xA3C[i] | carte dresseur (`MyStatus`) du joueur i |

Notre `update` (vtable privée) saute 4..0x17 après avoir appelé **0x3E0E24(ev, DataManager)**, qui prépare les arguments
de la liste (fin de l'étape 0x17 ; sans lui la liste lit des pointeurs nuls), et remplace 0x1B..0x2E par 3.
Résultats de la liste : 0/1 quitté, 2 échangé, 5 réseau, 6 délai.

## 2. `DllTradelist` (chargé à 0x6F3000, rechargé après chaque animation) [LIVE]
Veneers `ldr pc,[pc,#-4]` redirigés, tous ou aucun : 0x190 lien établi, 0x1A8 envoi, 0x1B8 réception, 0x1C0 mon index,
0x200 constructeur NetGame, 0x360 sauvegarde synchronisée, 0x208 0x218 0x378 0x548 0x550 0x558 0x820 (entrée, sortie,
erreurs). 0x370 (0x139650) ne sert que de signature.
Commandes : 1 Pokémon choisi (0x104 o, format équipe), 3/5/6/7 états, 8 et 9 (0x3C4 o) boîtes, 10 vérification finale
(1 = accord), 11 avant la sauvegarde. Un joueur reçoit aussi ses propres messages.
Mon index : [0x6179C0] cherché dans 0x686F10[0..3] ; écrits le temps de la séance, puis remis à 0.

## 3. Sauvegarde synchronisée
Première moitié 0x1E7554 / 0x1E74E4, seconde 0x45D70C / 0x1E72D8. Le Pokémon reçu n'entre dans l'équipe (en mémoire)
qu'APRÈS l'animation, juste avant cette sauvegarde.

**Piège [LIVE]** : l'archive de l'émulateur n'a pas de copie inactive (« host files do that on every write »). Dès la
première moitié, `main` contient l'échange. On garde donc une copie du fichier et on la remet en cas d'abandon.

    invité : 1 en mémoire -> (GO 1) -> 2 -> 3 écrit -> (GO 2) -> 4 -> 5 fini      (GO 3 : abandon -> 6)
    salon  : READY des deux -> GO 1 ; joueur 1 dit WRITTEN ; joueur 0 décide, note, dit COMMIT ; joueur 1 -> GO 2

Abandon = image de sauvegarde (0x76000 o, `*DataManager`) + équipe + fichier `main` remis.

| coupure | résultat |
|---|---|
| avant ou pendant le choix, confirmation, animation | rien n'a changé ; celui qui reste finit l'animation puis rentre |
| avant COMMIT | abandon des deux côtés |
| joueur 1 coupé entre WRITTEN et COMMIT | il est dans le doute : note, question au joueur 0 au prochain salon commun |
| après COMMIT | terminé des deux côtés, au besoin au chargement suivant |

Fichiers du dossier de données : `blueorb-trades.log` (les deux Pokémon de chaque échange, en clair),
`blueorb-trade-unfinished.txt` (issue 0 demander, 1 terminer, 2 annuler), `blueorb-save-before-trade.sav`,
`blueorb-trade-return.txt` (position d'origine si le jeu est fermé au point de rendez-vous).

**Risque restant** : dans le doute, tant que les deux joueurs ne se retrouvent pas dans un salon, les sauvegardes peuvent
diverger (un Pokémon en double, l'autre seulement dans le journal). La durée du doute est un aller du réseau. Si le
Pokémon à remplacer a été relâché ou échangé entre-temps, rien n'est modifié. Le remplacement différé ne rejoue pas
l'évolution et ne met pas à jour le détenteur.

## 4. Champs que le jeu modifie dans le Pokémon reçu [LIVE, sauvegardes comparées]
Somme de contrôle 0x06 ; PP 0x62-0x65 (remis au maximum) ; nom du détenteur 0x78 ; genre du détenteur 0x92 ;
géolocalisation 0x97 ; amitié du détenteur 0xA2, affection 0xA3, souvenir 0xA4-0xA6 et 0xA8 ; espèce 0x08 si évolution.
Œuf : somme de contrôle, PP, et date/lieu 0xD4-0xD6 et 0xDA. Tout le reste est identique, objet compris. Les statistiques
de combat (28 derniers octets) sont recalculées.

## 5. Lieu de rendez-vous
`MEETING` : Centre Pokémon de Poivressel (265). Il n'est utilisé que si les DEUX joueurs peuvent y aller : chacun envoie son
masque dans READY. Sinon la scène se lance sur place. Point de contrôle unique : `trade_can_warp`, dont le corps devient
`self.can_warp_to(system, zone, pos).is_ok()` à la fusion de WARPGUARD (`MEETING_DOORS` disparaît alors). À vélo ou en surf
(modèle différent de 0xAB fille / 0xAC garçon) : pas de téléportation. Le retour n'est pas soumis au contrôle.
