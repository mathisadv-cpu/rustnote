<img src="docs/icon.png" width="72" align="left" alt="">

# RustNote

Le bloc-notes de Windows, réécrit en Rust : natif, léger, sans IA ni compte.

[**Télécharger**](https://github.com/mathisadv-cpu/rustnote/releases/latest/download/rustnote-setup.exe) · [Site](https://mathisadv-cpu.github.io/rustnote/) · [Versions](https://github.com/mathisadv-cpu/rustnote/releases)

![RustNote en thème sombre](docs/sombre.png)

## Face au Bloc-notes de Windows 11

| | Bloc-notes | RustNote | Écart |
|---|---:|---:|---:|
| RAM (Gestionnaire des tâches) | 81,4 Mo | **2,7 Mo** | 30 fois moins |
| Mémoire réservée | 136,7 Mo | **4,4 Mo** | 31 fois moins |
| Place sur le disque | 18,0 Mo | **4,8 Mo** | 3,7 fois moins |

<sub>Une mesure sur un même PC le 31 décembre 2026, 8 secondes après l'ouverture : Bloc-notes 11.2607.14.0 et RustNote 1.0.0 avec un onglet vide. Le Bloc-notes a pu rouvrir des onglets de sa session précédente. La RAM varie avec les fichiers ouverts ; RustNote affiche la sienne dans sa barre d'état. Disque : dossier d'installation complet, désinstalleur compris.</sub>

## Ce qu'il fait

- **Onglets** à réordonner, à détacher vers une autre fenêtre, à rouvrir avec Ctrl+Maj+T.
- **Session conservée** : ferme sans enregistrer, tout revient à l'ouverture, même après un plantage.
- **Rechercher et remplacer** : casse, mot entier, retour au début ; « Tout remplacer » s'annule en une fois.
- **Markdown** : barre d'outils et mise en forme en direct. Le fichier reste du texte pur.
- **Encodages** : ANSI, UTF-16 LE/BE, UTF-8 avec ou sans BOM ; fins de ligne CRLF, LF et CR.
- **Orthographe** avec le correcteur de Windows, impression, zoom, thème clair ou sombre, interface en français et en anglais.
- **Mises à jour** depuis les releases de ce dépôt, contrôlées par empreinte SHA-256.

## Installer

Windows 10 (1809) ou plus récent, 64 bits ; l'interface est pensée pour Windows 11. L'installateur ne demande pas de droits administrateur. Il n'est pas signé : SmartScreen peut afficher un avertissement (« Informations complémentaires », puis « Exécuter quand même »).

`rustnote-portable.exe`, sur la page des versions, fonctionne sans installation. Réglages et session sont dans `%LOCALAPPDATA%\RustNote` ; la désinstallation les laisse en place.

## Confidentialité

La seule connexion automatique est la recherche de mise à jour, une fois par jour, auprès de l'API GitHub. Elle se désactive dans les paramètres. « Rechercher avec Bing » n'envoie la sélection que si tu le demandes.

## Compiler

```powershell
cargo build --release
cargo test
python tests/ui.py                                  # pilote la vraie fenêtre
iscc /DVersion=1.0.0 installer\rustnote.iss         # Inno Setup 6
```

Publier une version : changer `version` dans `Cargo.toml`, puis pousser le tag `vX.Y.Z`. GitHub Actions teste, compile et publie l'installateur.

## Sous le capot

Win32 directement, sans moteur web ni framework ; `windows` est la seule dépendance de l'application. L'interface est dessinée en Rust, et la zone de texte est RichEdit, le contrôle d'édition fourni par Windows : saisie asiatique et lecteurs d'écran y fonctionnent comme ailleurs. En revanche, onglets et menus dessinés ne sont pas encore exposés aux lecteurs d'écran.

RustNote n'est affilié ni à Microsoft ni à la Rust Foundation. Licence [MIT](LICENSE).
