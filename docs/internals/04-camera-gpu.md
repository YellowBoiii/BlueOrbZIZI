# 04 — Caméra, projection, GPU

## 1. Chaîne caméra du terrain (mesurée en zone 14) [VÉRIFIÉ live]

```
GM(0x62F7C4)+0x48 -> MapManager   (change à chaque zone)
MapManager+0x100  -> renderer      (0x082860B0)             (objet non polymorphe: *(u32)=0xFFFF..)
renderer+0xAA4    -> field::FieldStereoCamera   (0x14E342C0, tas linéaire, vptr = DllField+0x1075EC = 0x7FA5EC)
FieldStereoCamera+0x98 -> gfl::grp::g3d::Camera (0x14E35C50, vptr 0x5DDD6C, exe)
renderer+0xAB8    -> 0 (non utilisé dans ce run ; le code coop l'essaie en secours)
```

Champs de `FieldStereoCamera` lus (valeurs en ville) :

| Offset | Valeur | Interprétation |
|---|---|---|
| +0x34…+0x60 | **matrice identité 3×4** | ce que le coop lit comme « view » : **faux** → `validate_view_matrix` rejette → caméra de secours |
| +0x124 | 0.5236 (π/6) | champ de vision vertical 30° [DÉDUIT: valeur π/6] |
| +0x128 / +0x12C | 32.0 / 2000.0 | near / far [DÉDUIT] |
| +0x0CC / +0x10C | 15.85 | distance caméra–cible ? [INCONNU] |
| +0x0D4 / +0x114 | −40.74 | inclinaison (pitch, degrés) [DÉDUIT: constante dans la scène] |
| +0x0E0 / +0x0FC..+0x104 | 304.94 / (459, 20, 441) | cible/position mémorisée [INCONNU : ne suit pas le joueur en continu] |
| +0x148…+0x1B8 | vecteurs unitaires + grandes valeurs | **plans de frustum** (normales unitaires + distance), pas la matrice de vue [DÉDUIT: normes = 1] |

`gfl::grp::g3d::Camera` (0x14E35C50) : tableau de sous-objets de 0x60 (stéréo gauche/droit) avec matrices identité en tête ; sa projection n'a pas été retrouvée par le balayage du coop
(offset 0..0x180 : aucune matrice 4×4 valide). [VÉRIFIÉ live: scan négatif]

**Conclusion** : sur ce build la lecture CPU des matrices vue/projection via cette chaîne ne marche pas ; la source fiable est celle des **uniformes du vertex shader** (voir §2) ou un
décodage de `FieldStereoCamera` (+0x144…) à finir. Le diag du coop `Cam:follow` (toujours, jamais `Cam:3D`) le confirme. [VÉRIFIÉ live: diag affiché dans `status`]

Autres classes : `xy_system::CCameraULCD` (exe, 1 slot), `field::CCameraULCDTarget` (DllField, vtable offset 0x10748c), `field::FieldCameraSetting`, `gfl::grp::g3d::StereoCamera` (exe, 27 slots), `nw::gfx::Camera`. [VÉRIFIÉ statique: RTTI]

## 2. Côté GPU (zakuro)

Non re-vérifié par cette session (hors de mon périmètre d'outils) : l'agent ghost3d et `NOTES.md` rapportent que, dans une image du terrain, le joueur est dessiné par 6 appels consécutifs dont les registres de
uniformes de vertex shader `r25..r27` `.w` valent la position monde X/Y/Z, avec matrices de os et caméra/projection dans le même banc. [NON VÉRIFIÉ par docs: source NOTES.md ; cohérent avec les positions monde +0xEC lues en live : mon test `P:(423,2,369)` = valeurs de `status`]
Point d'ancrage dans le code : `crates/zakuro-gpu/src/lib.rs`, `Gpu::draw()` (~l.1090) et le mécanisme `Pass::Twin`/`swap_uniforms` de l'interpolation de frames. [VÉRIFIÉ statique: NOTES.md ; code non relu]

L'effet « Ultrawide 5:3 » désactive le culling de frustum à 0x004C9C58 (`zakuro_core::cheats`, log : *disabled ORAS 5:3 frustum culling at 0x004C9C58*) — adresse du `.text` patchée par zakuro (le log affiche aussi, une fois au démarrage, `access to unmapped guest address 0x004C9C58`, avant le mappage de l'exe). Nature exacte du code à cette adresse : [INCONNU]. [VÉRIFIÉ live: zakuro.log]
