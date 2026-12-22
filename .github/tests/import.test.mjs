// Playlist import: Apple Music / iTunes exports next to the older formats.
import assert from 'node:assert';
import { test } from 'node:test';
import { decodeText, isAppleLink, isApplePlist, parseApplePlist, parseImport } from '../../src/lib/playlistIo.ts';

const TXT = 'Name\tArtist\tComposer\tAlbum\tGrouping\tGenre\tTime\tTrack Number\n'
  + 'Dragostea Din Tei\tO-Zone\t\tDiscO-Zone\t\tDance\t213\t1\n'
  + 'Hello, "World"\tȘtefan & Co\t\tX\t\tPop\t100\t2\n';

test('Apple Music .txt export, UTF-16', () => {
  for (const [bom, be] of [[true, false], [false, false], [true, true]]) {
    let b = Buffer.from((bom ? '\ufeff' : '') + TXT.replaceAll('\n', '\r'), 'utf16le');
    if (be) b = Buffer.from(b).swap16();
    const rows = parseImport(decodeText(new Uint8Array(b)));
    assert.equal(rows.length, 2);
    assert.deepEqual([rows[0].title, rows[0].artist], ['Dragostea Din Tei', 'O-Zone']);
    assert.equal(rows[1].artist, 'Ștefan & Co');
  }
});

test('UTF-8 files still read as before', () => {
  assert.equal(decodeText(new TextEncoder().encode('Artist - Titlu ăîșț')), 'Artist - Titlu ăîșț');
  assert.deepEqual(parseImport('A - B\nC'), [{ artist: 'A', title: 'B' }, { artist: '', title: 'C' }]);
});

const XML = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Major Version</key><integer>1</integer>
  <key>Tracks</key><dict>
    <key>101</key><dict><key>Track ID</key><integer>101</integer><key>Name</key><string>Rock &#38; Roll</string><key>Artist</key><string>A &amp; B</string></dict>
    <key>102</key><dict><key>Track ID</key><integer>102</integer><key>Name</key><string>Two</string><key>Compilation</key><true/><key>Artist</key><string>C</string></dict>
    <key>103</key><dict><key>Track ID</key><integer>103</integer><key>Name</key><string>Ep 1</string><key>Podcast</key><true/></dict>
  </dict>
  <key>Playlists</key><array>
    <dict><key>Name</key><string>Library</string><key>Master</key><true/><key>Playlist Items</key><array><dict><key>Track ID</key><integer>101</integer></dict></array></dict>
    <dict><key>Name</key><string>Chill</string><key>Playlist Items</key><array>
      <dict><key>Track ID</key><integer>102</integer></dict><dict><key>Track ID</key><integer>101</integer></dict><dict><key>Track ID</key><integer>103</integer></dict></array></dict>
    <dict><key>Name</key><string>Empty</string></dict>
  </array></dict></plist>`;

test('Apple Music .xml export', () => {
  assert(isApplePlist(XML));
  assert(!isApplePlist('Artist - Title'));
  assert.deepEqual(parseApplePlist(XML), [
    { name: 'Chill', rows: [{ title: 'Two', artist: 'C' }, { title: 'Rock & Roll', artist: 'A & B' }] },
  ]);
  assert.deepEqual(parseApplePlist('<plist><dict></dict></plist>'), []);
});

test('Apple Music links', () => {
  assert(isAppleLink(' https://music.apple.com/ro/playlist/chill/pl.u-abc '));
  assert(!isAppleLink('https://music.apple.com/ro/artist/x/1'));
  assert(!isAppleLink('https://open.spotify.com/playlist/x'));
});
