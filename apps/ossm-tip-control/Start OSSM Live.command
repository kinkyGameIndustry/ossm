#!/bin/zsh

cd -- "${0:A:h}" || exit 1
export PATH="$PATH:/opt/homebrew/bin:/usr/local/bin"
umask 077

if ! command -v node >/dev/null || ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
  print 'Installeer Node.js 22 of nieuwer om OSSM Tip Control te starten.'
  read '?Druk op Enter om dit venster te sluiten.'
  exit 1
fi

if [[ ! -f config.json ]]; then
  print 'De app maakt bij deze eerste start config.json aan in de projectmap.'
  print 'Vul daarin onder ossm de url, key en code van je machine in en start opnieuw.'
fi
print 'OSSM Tip Control · Live'
print 'Open de Panel-link die hieronder verschijnt. Met Ctrl+C sluit je de app af.'
exec node ./src/main.js
