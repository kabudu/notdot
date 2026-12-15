"""Static accessibility contracts; not a substitute for VoiceOver/browser QA."""
import colorsys
from html.parser import HTMLParser
from pathlib import Path
import re
import unittest
ROOT = Path(__file__).resolve().parents[1]
class Markup(HTMLParser):
    def __init__(self, text):
        super().__init__(); self.tags=[]; self.feed(text)
    def handle_starttag(self, tag, attrs):
        self.tags.append((tag, dict(attrs)))
class Accessibility(unittest.TestCase):
    def setUp(self):
        self.markup=Markup((ROOT/'index.html').read_text())
    def test_labels_references_are_unique_and_resolve_and_dialogs_have_names(self):
        ids=[a['id'] for _,a in self.markup.tags if 'id'in a]
        self.assertEqual(len(ids),len(set(ids)))
        for tag,a in self.markup.tags:
            if tag=='dialog':self.assertIn('aria-labelledby',a)
            for attr in ('aria-controls','aria-labelledby','aria-describedby'):
                for ref in a.get(attr,'').split():self.assertIn(ref,ids,(a.get('id'),attr,ref))
        orb=next(a for _,a in self.markup.tags if a.get('id')=='orb')
        self.assertEqual(orb['role'],'button');self.assertIn('Enter',orb['aria-keyshortcuts'])
        status=next(a for _,a in self.markup.tags if a.get('id')=='orb-status')
        self.assertEqual(status['aria-live'],'polite')
    def test_normal_save_text_contrast_exceeds_wcag_aa_for_every_theme_hue(self):
        css=(ROOT/'style.css').read_text()
        rule=re.search(r'\.settings-footer \.primary-action\{([^}]+)',css)[1]
        saturation,lightness=map(lambda s:float(s)/100,re.search(r'background:hsl\(var\(--hue\),(\d+)%,(\d+)%\)',rule).groups())
        colour=re.search(r':root\{[^}]*color:#([0-9a-f]{6})',css)[1]
        fg=tuple(int(colour[i:i+2],16)/255 for i in (0,2,4))
        def luminance(rgb):
            return sum(w*(v/12.92 if v<=.04045 else ((v+.055)/1.055)**2.4) for v,w in zip(rgb,(.2126,.7152,.0722)))
        for hue in range(361):
            a,b=sorted((luminance(fg),luminance(colorsys.hls_to_rgb(hue/360,lightness,saturation))))
            self.assertGreaterEqual((b+.05)/(a+.05),4.5,f'hue {hue}')
    def test_switch_knob_is_distinguishable_from_selected_track_for_all_hues(self):
        css=(ROOT/'style.css').read_text()
        rule=re.search(r'\.switch-row input:checked\+\.switch-track\{([^}]+)',css)[1]
        sat,light=map(lambda s:float(s)/100,re.search(r'background:hsl\(var\(--hue\),(\d+)%,(\d+)%\)',rule).groups())
        knob=re.search(r'\.switch-track::after\{[^}]*background:#([0-9a-f]{6})',css)[1]
        rgb=tuple(int(knob[i:i+2],16)/255 for i in (0,2,4))
        def lum(c):return sum(w*(v/12.92 if v<=.04045 else ((v+.055)/1.055)**2.4) for v,w in zip(c,(.2126,.7152,.0722)))
        for hue in range(361):
            a,b=sorted((lum(rgb),lum(colorsys.hls_to_rgb(hue/360,light,sat))))
            self.assertGreaterEqual((b+.05)/(a+.05),3.0,f'hue {hue}')
    def test_native_visual_reports_accept_every_serialized_orb_mode(self):
        # This is a protocol compatibility check across the two independent
        # crates: a new UI mode must not be silently rejected by native logging.
        ui=(ROOT/'crates/notdot-orb/src/visual_state.rs').read_text()
        native=(ROOT/'src-tauri/src/main.rs').read_text()
        names=set(re.findall(r'Self::\w+\s*=>\s*"([a-z]+)"',ui))
        validator=native.split('async fn report_visual(',1)[1].split('.ok_or("Invalid visual mode")',1)[0]
        accepted=set(re.findall(r'"([a-z]+)"',validator))
        self.assertTrue(names)
        self.assertLessEqual(names,accepted)

    def test_production_markup_has_no_conversation_composer(self):
        self.assertFalse(any(t=='textarea' or a.get('id')in ('composer','text','reply') for t,a in self.markup.tags))
        self.assertIn('prefers-reduced-motion',(ROOT/'style.css').read_text())

    def test_settings_are_native_disclosures_and_intelligence_has_no_visible_selects(self):
        sections=[a for t,a in self.markup.tags if t=='details' and 'settings-section' in a.get('class','').split()]
        self.assertEqual(len(sections),15)
        ids={a.get('id') for a in sections}
        self.assertTrue({'voice-notes-section','backup-section','phones-section','web-section'}<=ids)
        self.assertTrue(any(a.get("id")=="session-section" for a in sections))
        self.assertTrue(all('open' not in a for a in sections))
        for ident in ('model','effort'):
            control=next(a for t,a in self.markup.tags if a.get('id')==ident)
            self.assertIn('hidden',control)
            self.assertEqual(control['aria-hidden'],'true')
        title=next(a for t,a in self.markup.tags if a.get('id')=='intelligence-toggle')
        self.assertEqual(title['aria-controls'],'intelligence-picker')

    def test_settings_categories_retain_all_controls_and_about_uses_product_language(self):
        sections=[a for t,a in self.markup.tags if t=='details' and 'settings-section' in a.get('class','').split()]
        self.assertEqual({a.get('data-settings-category') for a in sections}, {'personalise','voice','codex','memory','app'})
        tabs=[a for t,a in self.markup.tags if a.get('role')=='tab']
        self.assertEqual(len(tabs),5)
        self.assertEqual(sum(a.get('aria-selected')=='true' for a in tabs),1)
        self.assertTrue(all(a.get('type')=='button' and a.get('aria-controls')=='settings-content' for a in tabs))
        search=next(a for _,a in self.markup.tags if a.get('id')=='settings-search')
        self.assertEqual(search['type'],'search')
        self.assertEqual(search['maxlength'],'100')
        about=(ROOT/'index.html').read_text().split('id="about">',1)[1]
        self.assertNotIn('Rust',about)
        self.assertNotIn('WASM',about)
        self.assertNotIn('Tauri',about)

    def test_backup_passwords_are_labelled_never_prefilled_and_dialogs_are_in_product(self):
        for ident in ('backup-password','backup-password-repeat'):
            field=next(a for _,a in self.markup.tags if a.get('id')==ident)
            self.assertEqual(field['type'],'password')
            self.assertEqual(field['autocomplete'],'new-password')
            self.assertNotIn('value',field)
        confirm=next(a for _,a in self.markup.tags if a.get('id')=='backup-confirm')
        self.assertIn('hidden',confirm)
        self.assertEqual(confirm['aria-labelledby'],'backup-confirm-heading')
        source=(ROOT/'crates/notdot-orb/src/notes_panel.rs').read_text()
        for native in ('alert(','confirm(','prompt(','inner_html','set_inner_html'):
            self.assertNotIn(native,source)

    def test_people_enrollment_is_local_and_has_explicit_consent(self):
        controls={a.get('id'):(t,a) for t,a in self.markup.tags if a.get('id')}
        self.assertEqual(controls['people-section'][1]['data-settings-category'],'voice')
        self.assertEqual(controls['speaker-consent'][1]['type'],'checkbox')
        self.assertIn('disabled',controls['speaker-record'][1])
        self.assertIn('hidden',controls['speaker-enrol-save'][1])
        for ident in ('speaker-add','speaker-record','speaker-enrol-save','speaker-enrol-cancel','speaker-confirm-yes','speaker-confirm-no'):
            self.assertEqual(controls[ident][1]['type'],'button')
        self.assertEqual(controls['speaker-enrol-status'][1]['aria-live'],'polite')

    def test_canvas_focus_never_draws_a_rectangular_frame(self):
        css=(ROOT/'style.css').read_text()
        rules=re.findall(r'canvas:focus-visible\{([^}]+)',css)
        self.assertTrue(rules)
        for rule in rules:
            self.assertIn('outline:none',rule)
            self.assertIn('box-shadow:none',rule)
        self.assertTrue(any(a.get('id')=='panel-drag' for _,a in self.markup.tags))

    def test_voice_icons_share_the_same_coordinate_system_and_size(self):
        class Icons(HTMLParser):
            def __init__(self,text):
                super().__init__();self.button=None;self.icons={};self.feed(text)
            def handle_starttag(self,tag,attrs):
                attrs=dict(attrs)
                if tag=='button':self.button=attrs.get('id')
                if tag=='svg' and self.button in ('voice-toggle','preview-voice'):
                    self.icons[self.button]=(attrs.get('viewbox'),attrs.get('width'),attrs.get('height'))
            def handle_endtag(self,tag):
                if tag=='button':self.button=None
        icons=Icons((ROOT/'index.html').read_text()).icons
        self.assertEqual(icons['voice-toggle'],('0 0 24 24','16','16'))
        self.assertEqual(icons['voice-toggle'],icons['preview-voice'])

    def test_inactive_window_controls_act_on_the_first_click(self):
        # macOS gives an inactive app's first click to window activation unless
        # the web view accepts first mouse. Menu-opened panels are always in an
        # inactive app (cooperative activation), so every button needed two clicks.
        import json
        config=json.loads((ROOT/'src-tauri/tauri.conf.json').read_text())
        main=next(w for w in config['app']['windows'] if w['label']=='main')
        self.assertIs(main.get('acceptFirstMouse'),True)

    def test_update_panel_is_a_compact_accessible_dialog(self):
        controls={a.get('id'):(t,a) for t,a in self.markup.tags if a.get('id')}
        tag,panel=controls['update-panel']
        self.assertEqual(tag,'dialog')
        self.assertEqual(panel['aria-labelledby'],'update-panel-title')
        status=controls['update-panel-status'][1]
        self.assertEqual((status['role'],status['aria-live'],status['aria-atomic']),('status','polite','true'))
        self.assertEqual(controls['update-panel-bar'][1]['aria-label'],'Download progress')
        self.assertEqual(controls['update-panel-percent'][1]['aria-hidden'],'true')
        for ident in ('update-panel-install','update-panel-later','update-panel-retry'):
            self.assertEqual(controls[ident][0],'button')
            self.assertEqual(controls[ident][1]['type'],'button')
            self.assertIn('hidden',controls[ident][1])
        self.assertNotIn('hidden',controls['update-panel-close'][1])
        # WebKit focuses the dialog itself when nothing has autofocus; Close is
        # the safe control present in every state.
        self.assertIn('autofocus',controls['update-panel-close'][1])

    def test_update_menu_opens_the_panel_not_settings(self):
        ui=(ROOT/'crates/notdot-orb/src/app.rs').read_text()
        handler=ui.split('"notdot-updates", move |_| {',1)[1].split('});',1)[0]
        self.assertIn('update_panel::open',handler)
        self.assertNotIn('open_panel',handler)
        native=(ROOT/'src-tauri/src/main.rs').read_text()
        arm=native.split('"check-updates" => {',1)[1].split('"quit" =>',1)[0]
        self.assertIn("notdot-updates",arm)
        self.assertNotIn('check_updates',arm)
        self.assertNotIn('notdot-settings',arm)
