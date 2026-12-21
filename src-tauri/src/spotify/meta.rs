//! Song details through the librespot session (Spotify's own metadata
//! service) instead of the Web API: no Web API quota, and it covers what
//! Spotify took out of the Web API for apps in development mode (songs by
//! id in bulk, an artist's top songs).

use anyhow::{anyhow, Result};
use futures::{stream, StreamExt};
use librespot_core::{Session, SpotifyUri};
use librespot_metadata::image::{ImageSize, Images};
use librespot_metadata::{Artist, Metadata, Track as SpTrack};

use super::account;
use crate::models::Track;

/// A cover URL, the 300px one when there is one.
fn cover(images: &Images) -> Option<String> {
    let pick = images
        .iter()
        .find(|i| i.size == ImageSize::DEFAULT)
        .or_else(|| images.iter().find(|i| i.size == ImageSize::LARGE))
        .or_else(|| images.first())?;
    Some(format!("https://i.scdn.co/image/{}", pick.id.to_base16().ok()?))
}

fn uri(u: &SpotifyUri) -> Option<String> {
    u.to_uri().ok()
}

fn track_from(t: &SpTrack) -> Option<Track> {
    let al = &t.album;
    Some(Track {
        id: uri(&t.id)?,
        title: t.name.clone(),
        artists: t.artists.iter().map(|a| a.name.clone()).collect(),
        artist_ids: t.artists.iter().filter_map(|a| uri(&a.id)).collect(),
        album: Some(al.name.clone()).filter(|n| !n.is_empty()),
        album_id: uri(&al.id),
        duration: (t.duration > 0).then(|| (t.duration / 1000) as u32),
        cover: cover(&al.covers),
        is_video: false,
        is_episode: false,
    })
}

async fn one(session: &Session, id: &str) -> Option<Track> {
    let u = SpotifyUri::from_uri(id).ok()?;
    let t = SpTrack::get(session, &u).await.ok()?;
    track_from(&t)
}

/// Songs by id, in the order given; ones that fail to load are left out.
pub async fn tracks(ids: &[String]) -> Result<Vec<Track>> {
    let session = account::session().await?;
    let got: Vec<Option<Track>> = stream::iter(ids.iter().cloned())
        .map(|id| {
            let s = session.clone();
            async move { one(&s, &id).await }
        })
        .buffered(12)
        .collect()
        .await;
    Ok(got.into_iter().flatten().collect())
}

/// The artist's most played songs in the account's country.
pub async fn top_tracks(artist_id: &str) -> Result<Vec<Track>> {
    let session = account::session().await?;
    let u = SpotifyUri::from_uri(artist_id).map_err(|_| anyhow!("Not a Spotify artist: {artist_id}"))?;
    let a = Artist::get(&session, &u).await.map_err(|e| anyhow!("{e}"))?;
    let ids: Vec<String> = a.top_tracks.for_country(&session.country()).iter().filter_map(uri).take(10).collect();
    tracks(&ids).await
}
