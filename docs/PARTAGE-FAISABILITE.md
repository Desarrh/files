# Envoi de fichiers par lien (façon SwissTransfer) et synchro sur téléphone : note de faisabilité

Demande (6 décembre 2026) : clic droit, « Envoyer par lien ». Le destinataire récupère le fichier avec
un simple navigateur, tant que le PC est allumé. Et : que coûterait la synchro sur téléphone ?

## Envoi par lien

L'explorateur sert lui-même les fichiers : un petit serveur web intégré, sans dépendance, qui tourne en
arrière-plan (`Explorateur.exe --partage`, sans fenêtre). Il reste actif quand l'explorateur est fermé, tant que
des liens sont valables, puis s'arrête seul.

- **Lien** : jeton aléatoire de 128 bits, expiration, mot de passe facultatif, révocation en un clic, compteur
  de téléchargements.
- **Page de téléchargement** en français, aux couleurs de l'explorateur : liste des fichiers, tailles, bouton
  par fichier. La **reprise** d'un téléchargement coupé est gérée (requêtes `Range`).
- **Sécurité** : le serveur ne sert que les fichiers partagés, désignés par leur numéro et jamais par un chemin
  venu du lien. Pas de liste de dossiers, essais de mot de passe ralentis.

Comment le lien est joignable depuis Internet :

| | Tunnel Cloudflare rapide | Tailscale Funnel | Réseau local seulement | Ouvrir un port de la box |
|---|---|---|---|---|
| Compte à créer | non | oui | non | non |
| Installation | `cloudflared.exe` téléchargé à la demande (55,6 Mo, v2026.12.0, SHA-256 vérifié) | client Tailscale | rien | rien |
| Pare-feu Windows | **aucune demande** (serveur sur 127.0.0.1, connexions sortantes seulement) | aucune | une demande d'autorisation, la 1re fois | une demande |
| Réglage de la box | aucun | aucun | aucun | redirection de port (fragile, exposé) |
| Adresse du lien | `https://….trycloudflare.com`, **change si le PC redémarre** | stable (`https://pc.tailnet.ts.net`) | `http://192.168.x.x`, même box | IP publique, change parfois |
| Confidentialité | HTTPS jusqu'à Cloudflare, qui voit passer le fichier (comme SwissTransfer) | chiffré de bout en bout | réseau local, non chiffré | non chiffré, sauf certificat à gérer |
| Limites | service « pour essais » sans garantie, pas de compte = pas de domaine fixe | compte gratuit, quotas larges | même lieu seulement | — |

Recommandation : **tunnel Cloudflare rapide** par défaut. Il marche partout, sans compte, sans toucher à la box
ni au pare-feu. Pour les données d'audit confidentielles, la synchro (chiffrée de bout en bout) reste le bon outil.

## Synchro sur téléphone

| | Coût | Ce qu'il faut |
|---|---|---|
| **Android : Syncthing-Fork** (gratuit, maintenu, v2.1.7.1, APK de 19 Mo) | ~0,5 jour : afficher un **QR code** du code de ce PC dans l'explorateur | Installer l'appli, scanner le QR, accepter. Synchro automatique en arrière-plan (réglages d'économie de batterie à autoriser une fois). |
| **iPhone : Möbius Sync** (payant, quelques euros) | même QR code | iOS limite le travail en arrière-plan : la synchro se fait surtout quand l'appli est ouverte. |
| Notre propre appli mobile | plusieurs semaines, plus 99 $/an (Apple) et 25 $ une fois (Google) | à éviter tant que les applis existantes suffisent |

Les liens d'envoi marchent aussi sur téléphone (simple navigateur).
