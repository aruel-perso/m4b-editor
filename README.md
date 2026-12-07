# M4B Editor

Français · [English](README.en.md)

Éditeur de livres audio de bureau, avec interface FR/EN et CLI partageant le
même cœur Rust. Version de développement : **0.6.1**.

[Téléchargements officiels](https://github.com/aruel-perso/m4b-editor/releases)

Utilisez le MSI pour Windows x86_64, le DMG pour macOS ARM64 ou le DEB pour
Linux x86_64 (Ubuntu 24.04 ou compatible). Chaque plateforme propose aussi un
ZIP portable. Extrayez le ZIP en entier et gardez le dossier `bin/` des
outils multimédias avec l’application. Sous macOS, vous pouvez copier `M4B Editor.app` dans Applications.
Chaque paquet contient les sources correspondantes et les licences. Les
empreintes SHA-256 figurent dans les notes de version.

Créez ou ouvrez un projet `.m4bproj`, ajoutez les pistes, réglez l'ordre, les
chapitres, les métadonnées et la couverture, puis exportez le livre. Les anciens
projets `.json` restent des formats de compatibilité ; gardez leurs médias.
Le projet et le livre exporté sont deux fichiers distincts. Le CLI s'appelle
`m4b-editor-cli` ; consultez `m4b-editor-cli --help`.

Les exports AAC/M4B, MP3 et FLAC utilisent les encodeurs inclus. L’import ZIP
et RAR fonctionne hors ligne. Consultez le [guide des journaux de diagnostic](docs/diagnostics.md)
en cas de problème.

Les mises à jour exigent une signature Ed25519 et la vérification du contenu.
La migration depuis 0.3 utilise un dépôt de compatibilité et quelques anciens
noms techniques documentés dans [la procédure de livraison](docs/release.md).

[Développement](docs/development.md) · [Tests](docs/testing.md) ·
[Feuille de route](docs/roadmap.md) · [Licence GPL-3.0](LICENSE)

Les distributions doivent conserver les licences des dépendances et les sources
correspondantes. Pas de contournement DRM ni d'édition avancée de forme d'onde.

La page **Livre** réunit l’écoute et les commandes des pistes. Elle affiche leur
débit audio et la moyenne du livre pondérée par la durée. L’import ZIP et RAR
demande un mot de passe uniquement pour les archives chiffrées prises en charge.
Le nom de sortie combine du texte et des champs de métadonnées à glisser, avec
aperçu du nom résolu.

Les nouveaux projets utilisent le débit variable Standard en AAC et MP3. Les
projets existants gardent leur réglage. **Projet → Exporter les métadonnées M4B
uniquement…** crée un nouveau M4B avec les tags, chapitres et couverture du projet
tout en conservant les paquets audio d’origine. La recherche en ligne
affiche les éditions d’Open Library et de la Bibliothèque nationale de France
(BnF). Chaque source est activée par défaut et peut être désactivée séparément
dans les paramètres. L’aperçu laisse le projet intact. Appliquez séparément les
champs cochés et la couverture.

Les champs Série et Tome sont modifiables dans les métadonnées. Consultez la
[compatibilité des tags audio](docs/series-volume.md).
