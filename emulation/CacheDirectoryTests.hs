{-# LANGUAGE GHC2021 #-}
module Main (main) where

import Control.Concurrent (forkFinally, killThread, newEmptyMVar, putMVar, readMVar, takeMVar)
import Control.Exception (IOException, onException, throwIO, try)
import Control.Monad (forM_)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Emulation.CacheDirectory
import Emulation.CachedNativeBatch (cachedObservedBatch)
import FujiAF.Host (ensure, withTemporary)
import FujiAF.StorageBudget (StorageBytes (..))
import System.Directory (canonicalizePath, createDirectory, doesDirectoryExist, doesFileExist, getFileSize, listDirectory)
import System.FilePath ((</>), takeFileName)
import System.Posix.Files (createLink, createSymbolicLink, getSymbolicLinkStatus, isSymbolicLink, modificationTimeHiRes, setFileTimesHiRes)
import System.Timeout (timeout)

main :: IO ()
main = withTemporary "cache-directory-tests" $ \directory -> do
  root <- canonicalRoot directory
  first <- entry root 'a' 173
  second <- entry root 'b' 251
  third <- entry root 'c' 139
  let firstPath = ownedPath first
      secondPath = ownedPath second
      thirdPath = ownedPath third
      manifest path = path </> "manifest.json"
      age path = modificationTimeHiRes <$> getSymbolicLinkStatus (manifest path)
  setFileTimesHiRes (manifest firstPath) 1000 1000
  setFileTimesHiRes (manifest secondPath) 2000 2000
  setFileTimesHiRes (manifest thirdPath) 500 500
  firstBefore <- age firstPath
  secondBefore <- age secondPath
  ensure (firstBefore < secondBefore) "fixture timestamps do not represent distinct ages"
  touchManifest first
  firstAfter <- age firstPath
  secondAfter <- age secondPath
  ensure (firstAfter > secondAfter && secondAfter == secondBefore) "reuse did not refresh the older manifest past the other entry"
  firstBytes <- entryBytes firstPath
  thirdBytes <- entryBytes thirdPath
  let prune bytes = pruneCacheRoot root (MaintenanceInterval 0) (StorageBytes bytes) (takeFileName thirdPath)
  result <- prune (firstBytes + thirdBytes)
  ensure (result == MaintenanceComplete) "pruning did not meet the byte budget"
  assertPresent firstPath 173
  assertAbsent secondPath
  assertPresent thirdPath 139
  -- The retained entries are exactly at the measured budget. A repeated
  -- pass must not discard one until the budget decreases.
  exact <- prune (firstBytes + thirdBytes)
  ensure (exact == MaintenanceComplete) "exact budget was not complete"
  assertPresent firstPath 173
  assertPresent thirdPath 139
  reduced <- prune thirdBytes
  ensure (reduced == MaintenanceComplete) "reduced budget was not complete"
  assertAbsent firstPath
  assertPresent thirdPath 139
  oversize <- prune (thirdBytes - 1)
  ensure (oversize == MaintenanceDeferred (StorageBytes thirdBytes)) "protected published entry over budget was not deferred"
  assertPresent thirdPath 139
  retired <- listDirectory (directory </> "v1" </> "tmp")
  ensure (null retired) "eviction left retired entries in tmp"
  putStrLn "cache maintenance: promoted manifest survives; exact measured boundary, oldest eviction, newest exclusion and retired cleanup"

  activeRoot <- canonicalRoot (directory </> "active")
  busy <- entry activeRoot 'a' 173
  idle <- entry activeRoot 'b' 251
  published <- entry activeRoot 'c' 139
  let busyPath = ownedPath busy
      idlePath = ownedPath idle
      publishedPath = ownedPath published
  setFileTimesHiRes (manifest busyPath) 1000 1000
  setFileTimesHiRes (manifest idlePath) 2000 2000
  busyBytes <- entryBytes busyPath
  publishedBytes <- entryBytes publishedPath
  let pruneActive = pruneCacheRoot activeRoot (MaintenanceInterval 600) (StorageBytes publishedBytes) (takeFileName publishedPath)
  withCacheFlight activeRoot (takeFileName busyPath) $ do
    -- Hold the same flight lock a publisher/hit holds during its operation.
    -- Pruning must return without waiting for that lock.
    deferred <- timeout 5000000 pruneActive
    ensure (deferred == Just (MaintenanceDeferred (StorageBytes (busyBytes + publishedBytes)))) "active oldest candidate was not deferred"
    assertPresent busyPath 173
    assertAbsent idlePath
    assertPresent publishedPath 139
    stamped <- doesFileExist (directory </> "active" </> "v1" </> ".prune-stamp")
    ensure (not stamped) "deferred maintenance suppressed a later pass"
  completed <- pruneActive
  ensure (completed == MaintenanceComplete) "released active flight did not become eligible"
  assertAbsent busyPath
  assertPresent publishedPath 139
  putStrLn "cache maintenance: active oldest retained, idle evicted, exact deferred bytes, released flight immediately eligible"

  publishRoot <- canonicalRoot (directory </> "publish")
  firstAttempt <- prepare publishRoot 'a' 173
  secondAttempt <- prepare publishRoot 'b' 139
  firstSize <- entryBytes (ownedPath firstAttempt)
  secondSize <- entryBytes (ownedPath secondAttempt)
  let key = replicate 64
      total = firstSize + secondSize
      budget = StorageBytes (total - 1)
      interval = MaintenanceInterval 600
      destination name = directory </> "publish" </> "v1" </> name
      publishStamp = directory </> "publish" </> "v1" </> ".prune-stamp"
  start <- newEmptyMVar
  release <- newEmptyMVar
  results <- newEmptyMVar
  readyA <- newEmptyMVar
  readyB <- newEmptyMVar
  doneA <- newEmptyMVar
  doneB <- newEmptyMVar
  let publisher name attempt ready done = forkFinally
        (withCacheFlight publishRoot name $ do
          putMVar ready ()
          readMVar start
          publication <- publishPrepared publishRoot interval budget name attempt
          putMVar results (name, publication)
          readMVar release)
        (putMVar done)
  threadA <- publisher (key 'a') firstAttempt readyA doneA
  threadB <- publisher (key 'b') secondAttempt readyB doneB
  (older, newer) <- (do
    ready <- timeout 5000000 (takeMVar readyA >> takeMVar readyB)
    ensure (ready == Just ()) "publishers did not acquire their distinct flights"
    putMVar start ()
    observed <- timeout 5000000 ((,) <$> takeMVar results <*> takeMVar results)
    (old, new) <- case observed of
      Just ((a, (True, MaintenanceComplete)), (b, (True, MaintenanceDeferred remaining)))
        | remaining == StorageBytes total -> pure (a, b)
      Just ((b, (True, MaintenanceDeferred remaining)), (a, (True, MaintenanceComplete)))
        | remaining == StorageBytes total -> pure (a, b)
      _ -> fail ("overlapping publishers did not report exact combined accounting: " ++ show observed)
    assertPresent (destination (key 'a')) 173
    assertPresent (destination (key 'b')) 139
    stamped <- doesFileExist publishStamp
    ensure (not stamped) "over-budget concurrent publication retained a complete stamp"
    pure (old, new)) `onException` (killThread threadA >> killThread threadB)
  putMVar release ()
  takeMVar doneA >>= either throwIO pure
  takeMVar doneB >>= either throwIO pure
  retried <- pruneCacheRoot publishRoot interval budget newer
  ensure (retried == MaintenanceComplete) "released publishers did not allow full maintenance"
  assertAbsent (destination older)
  remainingBytes <- entryBytes (destination newer)
  thirdAttempt <- prepare publishRoot 'c' 401
  thirdSize <- entryBytes (ownedPath thirdAttempt)
  thirdPublished <- withCacheFlight publishRoot (key 'c') $
    publishPrepared publishRoot interval (StorageBytes (remainingBytes + thirdSize)) (key 'c') thirdAttempt
  ensure (thirdPublished == (True, MaintenanceComplete)) "recent stamp did not account an exact-bound publication"
  lowered <- pruneCacheRoot publishRoot interval (StorageBytes thirdSize) (key 'c')
  ensure (lowered == MaintenanceComplete) "recent accounting allowed a lowered budget to skip eviction"
  assertAbsent (destination newer)
  assertPresent (destination (key 'c')) 401
  withCacheFlight publishRoot (key 'c') $ quarantineEntry publishRoot (key 'c')
  quarantinedStamp <- doesFileExist publishStamp
  ensure (not quarantinedStamp) "quarantine did not invalidate committed byte accounting"
  putStrLn "cache publication: overlapping key flights, exact combined deferral, recent accounting and quarantine invalidation"

  forM_ [("legacy", B.empty), ("malformed", B.pack [49, 50])] $ \(label, stamp) -> do
    oldRoot <- canonicalRoot (directory </> label)
    old <- entry oldRoot 'a' 173
    prepared <- prepare oldRoot 'b' 139
    size <- entryBytes (ownedPath prepared)
    B.writeFile (directory </> label </> "v1" </> ".prune-stamp") stamp
    committed <- withCacheFlight oldRoot (key 'b') $
      publishPrepared oldRoot interval (StorageBytes size) (key 'b') prepared
    ensure (committed == (True, MaintenanceComplete)) "legacy or malformed stamp did not trigger full accounting"
    assertAbsent (ownedPath old)
    assertPresent (directory </> label </> "v1" </> key 'b') 139

  unknownRoot <- canonicalRoot (directory </> "unmeasured")
  known <- entry unknownRoot 'a' 173
  _ <- ownedDirectory (rootPath unknownRoot) ["v1", key 'b']
  B.writeFile (directory </> "unmeasured" </> "v1" </> ".prune-stamp") B.empty
  unmeasured <- pruneCacheRoot unknownRoot (MaintenanceInterval 0) (StorageBytes 1) (key 'c')
  case unmeasured of
    MaintenanceUnmeasured _ -> pure ()
    _ -> fail ("unmeasured committed subtree counted as zero: " ++ show unmeasured)
  assertPresent (ownedPath known) 173
  unknownStamp <- doesFileExist (directory </> "unmeasured" </> "v1" </> ".prune-stamp")
  ensure (not unknownStamp) "unmeasured committed subtree retained complete accounting"
  unknownAttempt <- prepare unknownRoot 'c' 139
  unknownPublication <- withCacheFlight unknownRoot (key 'c') $
    publishPrepared unknownRoot interval (StorageBytes 1) (key 'c') unknownAttempt
  case unknownPublication of
    (True, MaintenanceUnmeasured _) -> pure ()
    _ -> fail ("publication claimed measured completion despite unknown subtree: " ++ show unknownPublication)
  assertPresent (ownedPath known) 173
  assertPresent (directory </> "unmeasured" </> "v1" </> key 'c') 139
  completedStamp <- doesFileExist (directory </> "unmeasured" </> "v1" </> ".prune-stamp")
  ensure (not completedStamp) "unmeasured publication created complete accounting"
  putStrLn "cache publication: unmeasured committed subtree deferred without deleting measured entries"

  forM_
    [ ("invalid-marker", key 'b', BC.pack "{}")
    , ("wrong-schema", key 'b', markerFor 2 cacheVersion (key 'b'))
    , ("wrong-kind", key 'b', markerFor 1 "unrelated-format" (key 'b'))
    , ("wrong-key", key 'b', manifestFor (key 'c'))
    , ("non-key", "notes", manifestFor (key 'b'))
    ] $ \(label, name, marker) -> do
      scope <- canonicalRoot (directory </> label)
      valid <- entry scope 'a' 173
      outsider <- ownedDirectory (rootPath scope) ["v1", name]
      let outsiderPath = ownedPath outsider
          sentinel = BC.pack "unrelated sentinel"
      B.writeFile (outsiderPath </> "manifest.json") marker
      B.writeFile (outsiderPath </> "sentinel") sentinel
      unowned <- pruneCacheRoot scope (MaintenanceInterval 0) (StorageBytes 1) (key 'c')
      case unowned of
        MaintenanceUnmeasured _ -> pure ()
        _ -> fail ("unexpected ownership was accounted: " ++ show unowned)
      assertPresent (ownedPath valid) 173
      markerAfter <- B.readFile (outsiderPath </> "manifest.json")
      sentinelAfter <- B.readFile (outsiderPath </> "sentinel")
      ensure (markerAfter == marker && sentinelAfter == sentinel) "maintenance retired or rewrote an unrelated directory"
      stamp <- doesFileExist (directory </> label </> "v1" </> ".prune-stamp")
      ensure (not stamp) "unexpected ownership produced complete accounting"
  putStrLn "cache ownership: mismatched schema/kind/key and non-key directories retained with sentinel; no unrelated retirement or stamp"

  linkedRoot <- canonicalRoot (directory </> "linked")
  linked <- entry linkedRoot 'a' 173
  other <- entry linkedRoot 'b' 139
  let outsideSentinel = directory </> "outside-sentinel"
      link = ownedPath linked </> "linked-payload"
      outsideBytes = BC.pack "outside ordinary file"
  B.writeFile outsideSentinel outsideBytes
  createSymbolicLink outsideSentinel link
  linkResult <- pruneCacheRoot linkedRoot (MaintenanceInterval 0) (StorageBytes 1) (key 'c')
  case linkResult of
    MaintenanceUnmeasured _ -> pure ()
    _ -> fail ("linked subtree was accounted: " ++ show linkResult)
  linkedStatus <- getSymbolicLinkStatus link
  outsideAfter <- B.readFile outsideSentinel
  ensure (isSymbolicLink linkedStatus && outsideAfter == outsideBytes) "maintenance followed or retired a linked subtree"
  assertPresent (ownedPath linked) 173
  assertPresent (ownedPath other) 139

  sourceRoot <- canonicalRoot (directory </> "source")
  targetRoot <- canonicalRoot (directory </> "target")
  foreignAttempt <- prepare sourceRoot 'a' 173
  outsideAttempt <- ownedDirectory (rootPath targetRoot) ["elsewhere", key 'b'] >>= \owned -> populate owned (key 'b') 139
  localAttempt <- prepare targetRoot 'c' 251
  let publish name source = publishPrepared targetRoot interval (StorageBytes 10000) name source
  assertRefused (publish (key 'a') foreignAttempt)
  assertRefused (publish (key 'b') outsideAttempt)
  assertRefused (publish "notes" localAttempt)
  assertPresent (ownedPath foreignAttempt) 173
  assertPresent (ownedPath outsideAttempt) 139
  assertPresent (ownedPath localAttempt) 251
  assertRefused (publish (key 'd') localAttempt)
  assertPresent (ownedPath localAttempt) 251
  forM_ [key 'a', key 'b', key 'c', key 'd', "notes"] $ \name ->
    assertAbsent (directory </> "target" </> "v1" </> name)
  putStrLn "cache publication ownership: cross-root, outside-tmp, non-digest and marker/destination mismatch refused before rename"

  -- Check the actual mutable boundary before a batch can be read, executed
  -- or judged. A sibling with the same textual prefix remains independent.
  let isolated = directory </> "workspace-cache"
      sibling = directory </> "workspace-cache-results"
      alias = directory </> "workspace-cache-alias"
      nested = isolated </> "v1"
      runner = directory </> "not-a-runner"
      protected = isolated </> "sentinel"
      output = sibling </> "case.native-result.json"
      sentinelBytes = BC.pack "immutable sentinel"
  cache <- canonicalRoot isolated
  createDirectory nested
  createDirectory sibling
  createSymbolicLink isolated alias
  B.writeFile protected sentinelBytes
  forM_ [isolated, nested, alias, directory] $ \overlap -> do
    assertWorkspaceRefused (admitMutableWorkspace cache overlap)
    assertWorkspaceRefused (cachedObservedBatch isolated runner (overlap </> "batch.json"))
  assertWorkspaceRefused (admitMutableWorkspace cache (alias </> "not-created"))
  workspace <- admitMutableWorkspace cache sibling
  path <- mutableWorkspaceFile workspace "batch.json"
  B.writeFile path (BC.pack "batch fixture")
  canonicalSibling <- canonicalizePath sibling
  ensure (path == canonicalSibling </> "batch.json") "independent workspace was relocated"
  createSymbolicLink protected output
  assertWorkspaceRefused (mutableWorkspaceFile workspace "case.native-result.json")
  assertWorkspaceRefused (writeMutableWorkspaceFile workspace "case.native-result.json" (BC.pack "new result"))
  createSymbolicLink protected (sibling </> "linked-batch.json")
  assertWorkspaceRefused (cachedObservedBatch isolated runner (sibling </> "linked-batch.json"))
  let hardLinked = sibling </> "hard-linked.native-result.json"
      judgment = BC.pack "new judgment"
  createLink protected hardLinked
  writeMutableWorkspaceFile workspace "hard-linked.native-result.json" judgment
  actual <- B.readFile hardLinked
  ensure (actual == judgment) "mutable judgment did not replace its own directory entry"
  after <- B.readFile protected
  ensure (after == sentinelBytes) "overlapping workspace altered immutable cache contents"
  putStrLn "mutable cache boundary: overlapping roots and linked paths refused; independent sibling admitted and hard-linked result replaced without touching the original"
  where
    assertWorkspaceRefused action = do
      attempted <- try (action >> pure ()) :: IO (Either CacheEscape ())
      case attempted of
        Left _ -> pure ()
        Right _ -> fail "mutable workspace overlapped cache ownership"
    entry root key count = do
      owned <- ownedDirectory (rootPath root) ["v1", replicate 64 key]
      populate owned (replicate 64 key) count
    prepare root key count = do
      owned <- ownedDirectory (rootPath root) ["v1", "tmp", replicate 64 key]
      populate owned (replicate 64 key) count
    populate owned key count = do
      B.writeFile (ownedPath owned </> "manifest.json") (manifestFor key)
      B.writeFile (ownedPath owned </> "payload") (B.replicate count 42)
      pure owned
    markerFor :: Int -> String -> String -> B.ByteString
    markerFor version kind key = BC.pack ("{\"schema_version\":" ++ show version ++ ",\"kind\":\"" ++ kind ++ "\",\"key\":\"" ++ key ++ "\"}")
    manifestFor = markerFor 1 cacheVersion
    assertRefused action = do
      attempted <- try action :: IO (Either IOException (Bool, MaintenanceResult))
      case attempted of
        Left _ -> pure ()
        Right outcome -> fail ("unexpected publication admission: " ++ show outcome)
    entryBytes path = (+) <$> getFileSize (path </> "manifest.json") <*> getFileSize (path </> "payload")
    assertPresent path count = do
      body <- B.readFile (path </> "payload")
      ensure (body == B.replicate count 42) ("retained entry changed: " ++ path)
      marker <- B.readFile (path </> "manifest.json")
      ensure (marker == manifestFor (takeFileName path)) ("retained manifest changed: " ++ path)
    assertAbsent path = do
      present <- doesDirectoryExist path
      ensure (not present) ("evicted cache entry retained: " ++ path)
