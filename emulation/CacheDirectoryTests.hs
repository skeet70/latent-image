{-# LANGUAGE GHC2021 #-}
module Main (main) where

import qualified Data.ByteString as B
import Emulation.CacheDirectory
import FujiAF.Host (ensure, withTemporary)
import FujiAF.StorageBudget (StorageBytes (..))
import System.Directory (doesDirectoryExist, doesFileExist, getFileSize, listDirectory)
import System.FilePath ((</>), takeFileName)
import System.Posix.Files (getSymbolicLinkStatus, modificationTimeHiRes, setFileTimesHiRes)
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
  where
    entry root key count = do
      owned <- ownedDirectory (rootPath root) ["v1", replicate 64 key]
      B.writeFile (ownedPath owned </> "manifest.json") (B.pack [123, 125])
      B.writeFile (ownedPath owned </> "payload") (B.replicate count 42)
      pure owned
    entryBytes path = (+) <$> getFileSize (path </> "manifest.json") <*> getFileSize (path </> "payload")
    assertPresent path count = do
      body <- B.readFile (path </> "payload")
      ensure (body == B.replicate count 42) ("retained entry changed: " ++ path)
      marker <- B.readFile (path </> "manifest.json")
      ensure (marker == B.pack [123, 125]) ("retained manifest changed: " ++ path)
    assertAbsent path = do
      present <- doesDirectoryExist path
      ensure (not present) ("evicted cache entry retained: " ++ path)
