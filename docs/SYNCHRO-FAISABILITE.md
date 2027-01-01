# Synchro de dossiers entre PC : note de faisabilité

Le besoin : garder des dossiers à jour entre plusieurs PC (le sien, celui d’un proche, un NAS toujours
allumé), avec des versions précédentes et des conflits jamais écrasés. On doit pouvoir ajouter
n'importe quel dossier et inviter n'importe qui par un code. Usage : les bases de données des
audits Optiskan, qui peuvent être grosses et sont confidentielles.

Contrainte (réponse du 3 décembre 2026) : **tout doit être automatique**. Rien à
réactiver ni à mettre à jour à la main, sur aucun appareil. C'était son reproche à son Syncthing
actuel. Le code open source est accepté s'il est caché sous notre interface.

## Mesures (3 décembre 2026)

| | Piloter Syncthing | iroh (bibliothèque Rust) | Serveur maison sur le NAS |
|---|---|---|---|
| Taille ajoutée à l'exe | **0 Mo**. `syncthing.exe` v2.1.7 est téléchargé à la demande : zip de 14,3 Mo, exe de 34,8 Mo | **+10 à 13 Mo** : un exe minimal iroh 1.6.0 (`Endpoint::builder(N0).bind()`, profil release de l'explorateur) pèse **13,5 Mo**, 363 crates (tokio, rustls, reqwest…), à comparer aux 14 Mo de l'explorateur entier | 0 côté PC, mais un client à écrire |
| Fiabilité face à la perte de données | Éprouvée depuis 2014 par des millions d'utilisateurs. Versions échelonnées intégrées, conflits gardés en double (`.sync-conflict-…`), écritures atomiques, blocs vérifiés par SHA-256 | **À écrire nous-mêmes** : index, vecteurs de version, conflits, reprise, renommages, suppressions. C'est là que naissent les pertes de données | À écrire aussi, et un seul point de panne |
| Sécurité | TLS 1.3 de bout en bout, identité = empreinte de la clé de l'appareil, chaque appareil doit être accepté, accès retirable par dossier. Les relais publics ne voient que du chiffré | QUIC chiffré, identité = clé publique, « tickets » partageables : très bien, mais tout le contrôle d'accès est à écrire | TLS à monter, comptes à gérer, NAS exposé sur Internet |
| Box et NAT | Découverte globale, UPnP, QUIC, relais publics en secours | Connexion directe + relais n0 en secours : très bon | Il faut ouvrir un port sur la box du NAS : réglage réseau, et exposition |
| Temps de mise en œuvre | **1 jour** pour l'interface (fait, test de bout en bout en 11 s) | 2 à 4 semaines pour un moteur fiable, puis des mois de rodage | 2 à 3 semaines, plus l'exposition réseau |
| NAS (Linux, déjà équipé de Syncthing) | Marche tel quel : il suffit de l'ajouter par son code d'appareil | Il faudrait compiler et faire tourner notre programme dessus | Oui, mais voir ci-dessus |

## Choix : piloter Syncthing

Réinventer la synchro, et surtout la gestion des conflits, est la façon la plus sûre de perdre un
jour une base d'audit. Syncthing fait exactement ce qu'il faut et il est open source (MPL 2.0).
Ce qui gênait, c'était de devoir le relancer à la main. L'explorateur règle ça :

- **Activation en un clic** : menu ⋯, puis « Synchro de dossiers entre PC ». Syncthing est
  téléchargé depuis les releases GitHub officielles (adresse `github.com/syncthing/` seulement,
  empreinte SHA-256 vérifiée), dans `%LOCALAPPDATA%\Explorateur\synchro\`, avec sa propre config.
  Il ne touche pas à un Syncthing déjà installé.
- **Toujours en marche** : il tourne sans fenêtre et survit à la fermeture de l'explorateur. Il
  redémarre seul après un plantage (moniteur intégré à Syncthing). Il repart à chaque ouverture de
  session grâce à une entrée « Exécuter » de Windows (`Explorateur.exe --synchro`, sans fenêtre),
  réécrite si l'exe change de place. L'explorateur le relance aussi s'il le trouve arrêté.
- **Mises à jour automatiques** : celles de Syncthing lui-même (signées par l'équipe Syncthing,
  toutes les 12 h).
- **Confidentialité** : statistiques d'usage refusées et rapports de plantage coupés dès la
  création de la config. Les relais publics ne servent qu'en secours et ne voient que du chiffré.
- **Chaque appli marche seule** (DIRECTION §2, règle 4) : sans Syncthing (pas installé, arrêté,
  en panne), l'explorateur marche normalement. La barre latérale affiche « Arrêtée » et tout le
  reste fonctionne.

Réglages par dossier : versions **échelonnées sur 1 an** (choix : une version toutes les
30 s la 1re heure, une par heure le 1er jour, une par jour le 1er mois, une par semaine ensuite),
conflits **jamais supprimés** (`maxConflicts = -1`).

## Ce que l'explorateur ajoute (interface)

- Barre latérale « Synchro » : chaque dossier avec son état (à jour, en cours avec ce qu'il reste,
  conflits, PC connectés).
- Clic droit sur un dossier, puis « Synchroniser ce dossier… ». Sur un dossier synchronisé :
  inviter, appareils et accès, remonter le temps, conflits, arrêter.
- **Invitations** : un code `EXPLO1-…` valable 24 h. Il contient le code de l'appareil qui invite,
  le dossier et la date d'expiration. L'invité colle le code. Celui qui invite voit alors « X veut
  rejoindre » et accepte ou refuse : un code volé ne suffit pas pour entrer. On peut annuler une
  invitation, et retirer l'accès d'un appareil à tout moment.
- **NAS** : « Ajouter un appareil par son code ». Le code se trouve dans le Syncthing du NAS.
- **Pastilles** sur chaque fichier (QOL) : ✓ à jour, ↻ en cours, ⚠ conflit, ⊘ exclu. L'aperçu
  indique le **PC qui l'a modifié en dernier**, et quand.
- **Remonter le temps** (QOL, inédit) : un curseur « état du mardi à 18 h » qui liste les fichiers
  qui reviendraient à cet état, puis les restaure. La version actuelle est d'abord gardée, et les
  fichiers créés depuis restent en place.
- **Conflits côte à côte** (QOL) : les deux versions avec taille, date et début du texte. On garde
  l'une (l'autre va à la corbeille), ou les deux (« nom (de PC-Bob).ext »).
- **Ne pas synchroniser** (QOL) : clic droit sur un sous-dossier ou un fichier.

## Avec GitHub (mode dépôt)

Synchroniser un dossier Git entier entre deux PC actifs casse les dépôts : `.git` (index, références) modifié des
deux côtés en même temps, et des conflits entre la synchro et `git pull`. La règle est donc simple : **le code et
`.git` passent par GitHub, la synchro ne transporte que ce que Git ignore**.

- Clic droit sur le dossier du projet, puis « Synchroniser ce dossier… ». L'explorateur voit `.git` et liste ce
  que Git ignore, avec la taille. Pour Optiskan, le gros morceau est `experiences/ia-audit/resultats`, environ 1,5 Go.
- Ne partent jamais : `.git`, `node_modules`, les dossiers de build, les secrets (`.env*`, clés, `rclone.conf`). Le
  reste du code non plus : la dernière règle ignore tout ce qui n'a pas été choisi.
- Le dossier est créé en pause, reçoit ses règles, puis démarre : même au premier parcours, aucun fichier de code
  n'est envoyé.
- L'invitation emporte les règles. Le cofondateur clone le dépôt depuis GitHub, puis rejoint le dossier **dans son
  clone**. Chacun garde son `git pull` / `git push`, et les résultats arrivent tout seuls.
- Variante retenue pour Optiskan (dossier à part) : clic droit sur `experiences/ia-audit/resultats`, puis
  « Déplacer dans la synchro », vers `C:\Projets\Optiskan-donnees`. Le dossier est déplacé (même disque :
  instantané) et une jonction reste à sa place : le code du projet écrit toujours au même chemin, et Git ne voit
  rien. Chez le cofondateur, même geste dans son clone : ses résultats sont réunis avec ceux déjà reçus, sans rien
  écraser. Attention : une jonction Windows ne se résout pas dans un montage Docker.
- À éviter : forcer dans Git (`git add -f`) un fichier d'un dossier partagé.

## Vérifié

- Tests unitaires : codes d'invitation (expiration, code tronqué), configuration, client HTTP,
  release GitHub (adresse et SHA-256 exigés), conflits, plan de restauration, clé « Exécuter ».
- **Test de bout en bout avec le vrai Syncthing** (`synchro_bout_en_bout`, ignoré par défaut) :
  deux instances en boucle locale (127.0.0.1, sans découverte, relais ni NAT). On a vérifié avec
  `Get-NetTCPConnection` qu'aucun port n'est ouvert vers l'extérieur et qu'il n'y a aucune socket
  UDP. Le test enchaîne : invitation, demande, acceptation, arrivée d'un fichier, modification en
  retour, version gardée, restauration, mode dépôt (seul `resultats/` passe, ni le code ni le `.env`), arrivée
  signalée (12 Mo), exclusion, retrait d'accès.

## Limites et suite

- Le téléphone n'est pas couvert. L'appli Android de Syncthing a été arrêtée en 2024, d'où les
  relances manuelles gênantes.
- Au premier lancement réel, Windows demandera une fois d'autoriser `syncthing.exe` sur le réseau.
  Il faut accepter « Réseaux privés ».
- Sur le NAS : régler une fois, dans le Syncthing du NAS, les PC de l'équipe en « Accepter
  automatiquement » les dossiers.
- Pas de fichiers « à la demande » (comme OneDrive) : chaque PC garde une copie complète.
