// One place that decides which screen draws a route.
import React from "react";
import type { ScreenProps } from "../types";
import { Home } from "./HomeScreen";
import { Search } from "./SearchScreen";
import { Album } from "./AlbumScreen";
import { Artist } from "./ArtistScreen";
import { LinkScreen } from "./LinkScreen";
import { Release } from "./ReleaseScreen";
import { StationPage, Stations } from "./StationScreen";
import { MixPage } from "./MixScreen";
import LibraryHome from "./LibraryScreen";
import { PlaylistPicker } from "./PlaylistsScreen";
import { Songs } from "./CollectionScreen";
import { Account } from "./SettingsScreen";
import { PlanPage } from "./PlanScreen";
import { Help } from "./HelpScreen";
import { BlendPage } from "./BlendScreen";
import { Devices } from "./DevicesScreen";
import { Imports } from "./ImportsScreen";
import { Sources } from "./SourcesScreen";
import { Report } from "./ReportScreen";
import { Releases } from "./SavedAlbumsScreen";
import { Downloads } from "./DownloadsScreen";
import { FeaturePages, FeatureSettings } from "./FeatureScreen";
import { AroundPage, PeoplePage, ProfilePage } from "./ProfileScreen";
import Social from "./SocialScreen";

export function RouteScreen(props: ScreenProps) {
  const { kind, id = "", track, song, code, adding, page, item } = props.route;
  const key = `${kind}:${id}:${track?.id ?? song ?? code ?? ""}`;
  switch (kind) {
    // Offline, both lead with what can play. Without downloads, Home keeps the last page it showed.
    case "home": return props.offline && props.downloads.length ? <Downloads {...props} /> : <Home screen={props} />;
    case "search": return props.offline ? <Downloads key={key} {...props} /> : <Search key={key} screen={props} />;
    case "album": return id.startsWith("musicbrainz:global:album:") ? <Release key={key} screen={props} id={id} />
      : <Album key={key} screen={props} />;
    case "song": case "sharedPlaylist": return <LinkScreen key={key} screen={props} show={route => <RouteScreen {...props} route={route} />} />;
    case "artist": return <Artist key={key} screen={props} />;
    case "stations": return <Stations screen={props} />;
    case "station": return <StationPage key={key} screen={props} />;
    case "mix": return <MixPage key={key} screen={props} />;
    case "library": return <LibraryHome {...props} />;
    case "playlists": return adding ? <PlaylistPicker key={adding.ids[0]} {...props} adding={adding} /> : null;
    case "playlist": case "likes": case "history": return <Songs key={key} {...props} />;
    case "blend": return <BlendPage key={key} screen={props} />;
    case "settings": return <Account {...props} />;
    case "plan": return <PlanPage key={key} {...props} />;
    case "help": return <Help key={key} {...props} />;
    case "devices": return <Devices {...props} />;
    case "sources": return <Sources {...props} />;
    case "imports": return <Imports {...props} />;
    case "report": return <Report {...props} />;
    case "savedAlbums": return <Releases key={key} {...props} />;
    case "downloads": return <Downloads key={key} {...props} />;
    case "plugin": return <FeaturePages key={`${key}:${page}/${item}`} screen={props} />;
    case "plugins": return <FeatureSettings key={key} screen={props} />;
    case "member": return page ? <AroundPage key={`${key}:${page}`} screen={props} /> : <ProfilePage key={key} screen={props} />;
    case "people": return <PeoplePage screen={props} />;
    case "social": return <Social {...props} />;
    default: return null;
  }
}
