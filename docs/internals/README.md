# Fonctionnement interne de Pokémon Rubis Oméga / Saphir Alpha (tel qu'exécuté par BlueOrb/zakuro)

Documentation de référence pour le mode coop. **Chaque fait porte une étiquette de confiance** :

| Étiquette | Sens |
|---|---|
| **[VÉRIFIÉ live: …]** | observé dans le jeu en cours d'exécution avec le harnais (dump mémoire), la façon de reproduire est donnée |
| **[VÉRIFIÉ statique: …]** | lu directement dans la ROM (code.bin / .cro / RomFS), reproductible avec les scripts de `tools/` |
| **[PUBLIC: source]** | documentation communautaire (PKHeX, Project Pokémon, 3dbrew…) |
| **[DÉDUIT: raisonnement]** | conclusion logique, pas observée directement |
| **[INCONNU]** | non établi |

Cible : Omega Ruby (`000400000011C400`, `sango-1`, v1.4 comme chargé par le projet). Alpha Sapphire (`…C500`, `sango-2`) a une
structure quasi identique mais **les adresses diffèrent** (taille de `.text` 0x4795FC en AS contre 0x479604 en OR) : ne jamais
réutiliser `config/symbols.txt` (qui vient de AS) pour une adresse OR sans la revérifier. [VÉRIFIÉ statique: en-tête exheader
des deux ROMs/`blueorb.toml`].

## Index

| Fichier | Contenu |
|---|---|
| [01-recompilation.md](01-recompilation.md) | comment le jeu est recompilé/exécuté, où sont les artefacts, comment retrouver une fonction par adresse, plan mémoire, modules .cro |
| [02-managers-et-sauvegarde.md](02-managers-et-sauvegarde.md) | graphe de gestionnaires (GameManager…), singletons, équipe/PK6, sauvegarde (MyStatus, genre), événements |
| [03-objets-champ.md](03-objets-champ.md) | tableau `MoveModel` (stride 0xAB0), chaque champ vérifié, PNJ, joueur, genre/tenues |
| [04-camera-gpu.md](04-camera-gpu.md) | caméras, projection, côté GPU |
| [05-combat.md](05-combat.md) | combat, rencontres, détection début/fin, ajout d'un allié |
| [06-cartes-zones.md](06-cartes-zones.md) | zones/cartes/warps |
| [FUNCTION-MAP.md](FUNCTION-MAP.md) | carte des fonctions nommées, par sous-système |
| [ARCHITECTURE-COOP.md](ARCHITECTURE-COOP.md) | comment le runtime coop consomme ces structures + **tableau de vérification de chaque offset** |
| [symbols/](symbols/) | `symbols_named.csv` (≈20 700 fonctions nommées), `function_starts.csv` (≈74 000 débuts de fonction), `classes.csv` (3 598 classes RTTI), scripts d'import Ghidra / IDA |
| [tools/](tools/) | scripts Python qui produisent tout ce qui précède à partir de la ROM + patch du harnais |

## Les 6 découvertes qui changent la façon de travailler

1. **Le jeu contient du RTTI complet** (noms de classes C++ mangled, p. ex. `N5field6mmodel9MoveModelE`) → 3 598 classes, 3 403 vtables
   nommées ; pour tout objet du tas, `*(u32*)obj` donne le nom de la classe (voir `01-recompilation.md` §5). [VÉRIFIÉ statique + live]
2. Les `.cro` (DllField, DllBattle…) sont **chargés à l'exécution** à des adresses invitées variables (DllField = 0x006F3000 dans nos runs) ;
   leurs fonctions se nomment `m029_f_000XXXXX` (offset dans le module) dans le C généré. [VÉRIFIÉ live: zakuro.log]
3. **`MoveModel::+0x0E` n'est pas un "obj code" mais l'ID de zone** et `+0x10` n'est pas un "move code" mais l'ID de modèle/chara. [VÉRIFIÉ live]
4. L'écriture `MapManager+0xF8 = zone` **ne téléporte pas** (consommée en 1 frame, la zone ne change pas). [VÉRIFIÉ live]
5. La « vue » lue dans `FieldStereoCamera+0x34` est une **matrice identité** : le coop retombe toujours sur la caméra de secours. [VÉRIFIÉ live]
6. Le genre vit dans `MyStatus+5` ; le modèle du joueur est une **classe** (`DressUpIHero` garçon / `DressUpIHeroine` fille). [PUBLIC+VÉRIFIÉ / DÉDUIT]

## Reproduire

Voir `tools/README.md`. Les dumps live utilisent quatre commandes ajoutées à `automation.rs` (`dump`, `maps`, `find32`, `wr`),
patch fourni dans `tools/automation_dump_patch.rs.txt`.
