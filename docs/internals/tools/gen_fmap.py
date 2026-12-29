import json,re,collections,csv,sys
vts=json.load(open('vtables.json')); CB=0x40000000
db=json.load(open('db.json'))
BASES={'DllField':0x6F3000}
def addr(mod,f):
    if f>=CB: return mod,f-CB
    return 'exe',f
def row(cls,mod):
    out=[]
    cand=[v for v in vts if v['cls']==cls and v['mod']==mod and v['ott']==0]
    if not cand: return out
    v=cand[0]
    for slot,f in enumerate(v['entries']):
        if not f: out.append((slot,None,None)); continue
        m,a=addr(mod,f)
        out.append((slot,m,a))
    return out
SECT=collections.OrderedDict([
 ('Boucle de jeu / processus / événements',[('gamesystem::GameProcManager','exe'),('gamesystem::GameProc','exe'),('gamesystem::GameEvent','exe'),('gfl::proc::BaseProcess','exe'),('gfl::proc::Manager','exe'),('gamesystem::ForcedReturnManager','exe'),('field::FieldmapProc','DllField')]),
 ('Événements de champ (combat, warp, script)',[('field::EventBattleCall','exe'),('field::EventBattleReturn','exe'),('field::EventCaptureCall','exe'),('field::EventNetworkBattleCall','exe'),('field::EventMapChangeDefault','exe'),('field::EventMapChangeTeleport','exe'),('field::EventMapChangeCore','exe'),('field::EventScriptCall','exe'),('field::EventProcessCall','exe'),('field::EventSubScreen::EventFieldMenu','exe'),('field::EventEncountEffect','DllField'),('field::EventBattleDll','exe')]),
 ('Objets de champ (MoveModel)',[('field::mmodel::MoveModelBase','exe'),('field::mmodel::MoveModel','exe'),('field::PlayerWork','exe'),('field::mmodel::DrawCodeHero','DllField'),('field::mmodel::MoveCodeTrainerPair','DllField'),('field::script::ScriptObject','exe'),('field::script::AIObject','exe'),('field::script::InteractiveObject','exe'),('field::script::RegularObject','exe')]),
 ('Sauvegarde / joueur / équipe',[('savedata::SaveData','exe'),('savedata::MyStatus','exe'),('savedata::PokePartySave','exe'),('savedata::Encount','exe'),('savedata::Situation','exe'),('savedata::Misc','exe'),('savedata::MoveModelSave','exe'),('savedata::PlayTime','exe'),('field::EventWork','exe'),('pml::pokepara::PokemonParam','exe'),('pml::pokepara::CoreParam','exe')]),
 ('Habillage / genre du joueur',[('xy_system::dress_up::DressUpManager','exe'),('xy_system::dress_up::DressUpIHero','exe'),('xy_system::dress_up::DressUpIHeroine','exe'),('xy_system::dress_up::DressUpFieldHeroCore','exe'),('xy_system::dress_up::DressUpFieldHeroineCore','exe'),('xy_system::dress_up::DressUpBattleHero','exe'),('xy_system::dress_up::DressUpBattleHeroine','exe'),('app::kisekae::Manager','exe')]),
 ('Caméra',[('field::FieldStereoCamera','DllField'),('field::FieldCameraSetting','DllField'),('field::CCameraULCDTarget','DllField'),('xy_system::CCameraULCD','exe'),('gfl::grp::g3d::Camera','exe'),('gfl::grp::g3d::StereoCamera','exe')]),
 ('Combat',[('btl::BattleMainProc','DllBattle'),('btl::BattleViewSystem','DllBattle'),('btl::app::BattleParameterAccessor','DllBattle'),('btl::BtlvModelTrainer','DllBattle')]),
])
out=['# FUNCTION-MAP — fonctions identifiées, par sous-système','',
'Légende de confiance (colonne *Preuve*) : **S** = nom de classe [VÉRIFIÉ statique: RTTI] et position dans la vtable [VÉRIFIÉ statique] ; le **rôle** d\'un slot est [DÉDUIT] sauf indication contraire.',
'Adresse : `exe` = adresse invitée absolue ; `DllXxx` = offset dans le .cro (adresse invitée = base de chargement + offset ; DllField a toujours été vu à 0x006F3000 dans nos runs).',
'Les fonctions non virtuelles ne sont pas nommées par le RTTI : elles apparaissent soit comme **ctor?** (fonction qui pose le vptr de la classe), soit dans la liste manuelle ci-dessous.','',
'Fichiers machine : `symbols/symbols_named.csv` (≈20 700 noms), `symbols/function_starts.csv`, `symbols/classes.csv`.','',
'## Fonctions nommées à la main (désassemblage + preuve live)','',
'| Adresse | Nom proposé | Rôle | Signature supposée | Appelants/appelés | Preuve |','|---|---|---|---|---|---|',
'| exe 0x00106ECC | `GameManager::GameManager` | construit le GameManager, enregistre `this` dans le slot 0x62F7C4, alloue 0x5000 dans le tas | `GameManager* (GameManager*, Heap*, Heap*)` | appelé au démarrage | [VÉRIFIÉ statique: désassemblage ; slot VÉRIFIÉ live] |',
'| exe 0x0014E348 | `GameManager::Get` | renvoie `*(0x62F7C4)` | `GameManager* ()` | 4 utilisateurs directs | [VÉRIFIÉ statique + live] |',
'| exe 0x0014E358 | `GetGlobal_62F808` | renvoie `*(0x62F808)` (struct non polymorphe, 12 utilisateurs) | `void* ()` | | [VÉRIFIÉ statique] rôle [INCONNU] |',
'| exe 0x0011F8C0 | `field::mmodel::MoveModel::MoveModel` | constructeur (vptr 0x5DF370) | `MoveModel* (MoveModel*)` | appelle 0x12C430, helper 0x10018C | [VÉRIFIÉ statique] |',
'| exe 0x0012C430 | `field::mmodel::MoveModelBase::MoveModelBase` | constructeur de base : met à zéro +0x04..+0x60, vecteurs, matrices | `(MoveModelBase*)` | | [VÉRIFIÉ statique: désassemblage ; nom DÉDUIT du vptr 0x5DF360] |',
'| exe 0x003F4558 | `field::mmodel::MoveModel::~MoveModel` (D1) | destructeur (slot 0 de la vtable) | | | [VÉRIFIÉ statique: slot] |',
'| exe 0x003D655C | `field::EventMapChangeDefault::EventMapChangeDefault` | constructeur de l\'événement de changement de carte standard | `(Event*, FieldManager*, ?, MapChangeParam)` | | [VÉRIFIÉ statique: stocke le vptr 0x5DF19C ; paramètres DÉDUITS] |',
'| exe 0x0010018C | `ctor_array_helper` (`__aeabi_vec_ctor`‑like) | construit N éléments de taille S avec un ctor | `(void*, ctor, size, n)` | MoveModel ctor | [DÉDUIT] |',
'| exe 0x00100000 | `_start / __ctr_start` | point d\'entrée de l\'exe | | appelle 0x100024 (clear bss), 0x1063D4… | [VÉRIFIÉ statique: C généré f_00100000] |',
'| exe 0x00100024 | `__clear_bss` | | | | [PUBLIC: symbols AS repo `config/user_symbols.txt` (même nom pour AS)] |','']
for sec,items in SECT.items():
    out+=['## '+sec,'']
    for cls,mod in items:
        r=row(cls,mod)
        if not r: out.append(f'- `{cls}` ({mod}) : pas de vtable trouvée.'); continue
        cv=[v for v in vts if v['cls']==cls and v['mod']==mod and v['ott']==0][0]
        vt=cv['vtable']-(CB if cv['vtable']>=CB else 0)
        out.append(f'### `{cls}` — vtable {mod}+0x{vt:X}' if mod!='exe' else f'### `{cls}` — vtable 0x{vt:08X}')
        out.append(''); out.append('| slot | adresse | nom |'); out.append('|---|---|---|')
        for slot,m,a in r:
            if a is None: out.append(f'| {slot} | — | (nul / pure virtual) |'); continue
            key=f'{m}:{a:x}'; nm=''
            for t in (0,1):
                v=db.get(f'{m}:{(a|t):x}')
                if v and v['names']:
                    best=None
                    for n in v['names']:
                        if n[0].startswith(cls) : best=n[0]; break
                    nm=best or v['names'][0][0]; break
            if '::vfn_' in nm and slot==0: nm=nm
            out.append(f'| {slot} | {m} 0x{a&~1:X}{" (Thumb)" if a&1 else ""} | {nm} |')
        out.append('')
open('FUNCTION-MAP.md','w',encoding='utf-8').write('\n'.join(out))
print(len(out))
