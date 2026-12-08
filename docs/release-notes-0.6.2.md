# M4B Editor 0.6.2

## Corrections

- Les exports M4B classiques longs ne sont plus limités par l'ancien plafond
  fixe de 256 Mio du muxeur. Les budgets sont calculés séparément pour le
  muxage, l'inspection et la vérification audio complète.
- Contrôle préalable des ressources disponibles avec messages explicites en
  cas de mémoire insuffisante, sans conversion silencieuse vers un MP4 fragmenté.
- Validation renforcée des tables MP4 et des pochettes, détection des erreurs
  d'index même lorsque FFmpeg retourne un code de succès, et contrôle de la
  quantité d'audio décodée avant publication du fichier.

## Téléchargements

- **Windows x86_64** : installateur MSI recommandé ; ZIP portable également fourni.
- **macOS ARM64** : DMG et ZIP.
- **Linux x86_64** : DEB et ZIP.

Les paquets incluent FFmpeg/ffprobe, les licences et les sources correspondantes.
Les manifestes de mise à jour sont signés avec la clé habituelle du projet.

## Limites

Le format de sortie reste un M4B classique. La durée maximale dépend de la
mémoire disponible et des limites de sécurité ; la prise en charge n'est pas
illimitée. Les tests synthétiques ne constituent pas une certification de tous
les lecteurs ni une validation de chaque livre utilisateur. La validation Wine
n'est pas une certification Windows native ; les signatures macOS ad hoc ne
sont pas une notarisation Apple.
