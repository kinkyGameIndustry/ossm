#!/bin/zsh

# Finder starts .command files in Terminal. Keep the window open for the logs
# and Ctrl+C, which lets the app stop the machine and shut down cleanly.
cd -- "${0:A:h}" || exit 1
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

if ! command -v node >/dev/null 2>&1; then
  print 'Node.js 22 of nieuwer is nodig. Installeer Node.js en probeer opnieuw.'
  read '?Druk op Enter om dit venster te sluiten.'
  exit 1
fi

if ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
  print 'Node.js 22 of nieuwer is nodig. Werk Node.js bij en probeer opnieuw.'
  read '?Druk op Enter om dit venster te sluiten.'
  exit 1
fi

print ''
print 'Testomgeving met echte OSSM'
print 'Testdashboard: http://127.0.0.1:8091/'
print 'Bedieningspaneel: http://127.0.0.1:4848/panel.html#token=sim'
print 'De machine kan bewegen wanneer je de dieptetest of START gebruikt.'
print 'Laat dit venster open. Druk op Ctrl+C om alles te stoppen.'
print ''

if [[ ! -f sim/.runtime/real.json ]]; then
  print 'Bij de eerste start wordt sim/.runtime/real.json aangemaakt.'
  print 'Vul daarin de OSSM-toegangssleutel en controlecode in en start opnieuw.'
  print ''
fi

node sim/start.js --real
result=$?
print ''
print 'De testomgeving is afgesloten.'
read '?Druk op Enter om dit venster te sluiten.'
exit $result
