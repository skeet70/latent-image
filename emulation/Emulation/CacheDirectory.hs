{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE ForeignFunctionInterface #-}
module Emulation.CacheDirectory
  ( CacheRoot (..)
  , OwnedPath
  , MutableWorkspace
  , admitMutableWorkspace
  , mutableWorkspacePath
  , mutableWorkspaceFile
  , writeMutableWorkspaceFile
  , CacheEscape
  , refuseEscape
  , rootPath
  , ownedPath
  , ownedCacheRoot
  , ownedRelative
  , ownedChild
  , admitDirectory
  , ownedDirectory
  , canonicalRoot
  , requireDirectory
  , ownedFilePresent
  , readOwnedRegular
  , cacheVersion
  , manifestLimit
  , isDigestText
  , withCacheFlight
  , MaintenanceInterval (..)
  , publishPrepared
  , quarantineEntry
  , MaintenanceResult (..)
  , touchManifest
  , pruneCacheRoot
  ) where

import Control.Concurrent (threadDelay)
import Control.Exception (Exception, IOException, bracket, bracketOnError, catch, onException, throwIO, try)
import Control.Monad (forM, when)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.List (isPrefixOf, sortOn)
import Data.Time.Clock.POSIX (POSIXTime, getPOSIXTime)
import Foreign.C.Error (eAGAIN, eWOULDBLOCK, getErrno, throwErrno)
import Foreign.C.Types (CInt (..))
import GHC.Clock (getMonotonicTimeNSec)
import FujiAF.Host (ensure, failH, get, integer, jsonRead, readRegularWith, str)
import FujiAF.StorageBudget (StorageBytes (..))
import System.Directory (canonicalizePath, createDirectoryIfMissing, listDirectory, removeDirectoryRecursive, removeFile, renameDirectory, renameFile)
import System.FilePath (addTrailingPathSeparator, isValid, takeFileName, (</>))
import System.IO (hClose, openBinaryTempFile)
import System.IO.Error (isAlreadyExistsError, isDoesNotExistError, tryIOError)
import System.Posix.Files (fileSize, getSymbolicLinkStatus, isDirectory, isRegularFile, isSymbolicLink, modificationTimeHiRes, setFileTimesHiRes)
import System.Posix.IO (FdOption (CloseOnExec), OpenFileFlags (creat), OpenMode (ReadWrite), closeFd, defaultFileFlags, openFd, setFdOption)
import System.Posix.Process (getProcessID)
import System.Posix.Types (Fd (..))

foreign import ccall unsafe "flock" flock :: CInt -> CInt -> IO CInt

-- | The caller-selected cache root, resolved once so an intentional alias (a
-- symlinked cache directory) keeps working while everything below it is owned.
newtype CacheRoot = CacheRoot FilePath deriving (Eq)

-- | A cache-owned path carrying its canonical root and the relative components
-- already admitted as non-symbolic directories.
data OwnedPath = OwnedPath CacheRoot [FilePath]

ownedPath :: OwnedPath -> FilePath
ownedPath (OwnedPath (CacheRoot base) components) = foldl (</>) base components

ownedCacheRoot :: OwnedPath -> CacheRoot
ownedCacheRoot (OwnedPath root _) = root

ownedRelative :: OwnedPath -> [FilePath]
ownedRelative (OwnedPath _ components) = components

ownedChild :: OwnedPath -> [FilePath] -> OwnedPath
ownedChild (OwnedPath root components) extra = OwnedPath root (components ++ extra)

rootPath :: CacheRoot -> OwnedPath
rootPath root = OwnedPath root []

-- | A path violates ownership: a cache path escapes, or a mutable workspace
-- overlaps the cache. Refuse rather than following the path.
newtype CacheEscape = CacheEscape String
  deriving (Show)

instance Exception CacheEscape

refuseEscape :: String -> IO a
refuseEscape = throwIO . CacheEscape

withinRoot :: CacheRoot -> FilePath -> Bool
withinRoot (CacheRoot base) = withinPath base

withinPath :: FilePath -> FilePath -> Bool
withinPath base resolved =
  resolved == base || addTrailingPathSeparator base `isPrefixOf` resolved

-- | Mutable batch inputs and results must have a root disjoint from the
-- immutable cache, including ancestor directories that could contain it.
data MutableWorkspace = MutableWorkspace CacheRoot FilePath

admitMutableWorkspace :: CacheRoot -> FilePath -> IO MutableWorkspace
admitMutableWorkspace root@(CacheRoot cache) directory = do
  resolved <- canonicalizePath directory
  when (withinRoot root resolved || withinPath resolved cache)
    (refuseEscape ("mutable workspace overlaps the native cache: " ++ resolved))
  pure (MutableWorkspace root resolved)

mutableWorkspacePath :: MutableWorkspace -> FilePath
mutableWorkspacePath (MutableWorkspace _ directory) = directory

-- | Batch inputs and generated result files are ordinary files directly in
-- the admitted workspace. A pre-existing symbolic link is not a workspace
-- file, including a dangling link whose target may be part of the cache.
mutableWorkspaceFile :: MutableWorkspace -> FilePath -> IO FilePath
mutableWorkspaceFile (MutableWorkspace root directory) name = do
  ensure (isValid name && name == takeFileName name && name `notElem` ["", ".", ".."])
    "mutable workspace file is not a single name"
  let path = directory </> name
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left problem | isDoesNotExistError problem -> pure ()
    Left problem -> throwIO problem
    Right entry -> when (not (isRegularFile entry))
      (refuseEscape ("mutable workspace path is not an ordinary file: " ++ path))
  resolved <- canonicalizePath path
  when (withinRoot root resolved)
    (refuseEscape ("mutable workspace file overlaps the native cache: " ++ resolved))
  pure path

-- | Replace a result's directory entry, rather than truncating an existing
-- inode that might also have a hard link elsewhere. Keep partial writes out
-- of the visible result path.
writeMutableWorkspaceFile :: MutableWorkspace -> FilePath -> B.ByteString -> IO ()
writeMutableWorkspaceFile workspace name bytes = do
  destination <- mutableWorkspaceFile workspace name
  bracketOnError
    (openBinaryTempFile (mutableWorkspacePath workspace) ".native-result-")
    (\(path, handle) -> do
      hClose handle `catch` \(_ :: IOException) -> pure ()
      removeFile path `catch` \(_ :: IOException) -> pure ())
    (\(path, handle) -> do
      B.hPut handle bytes
      hClose handle
      renameFile path destination)

-- | Check every existing component for a symbolic link. A missing component
-- ends the walk because nothing below it can exist.
admitComponents :: FilePath -> [FilePath] -> IO ()
admitComponents parent = go parent
  where
    go _ [] = pure ()
    go base (component : rest) = do
      let path = base </> component
      status <- tryIOError (getSymbolicLinkStatus path)
      case status of
        Left problem | isDoesNotExistError problem -> pure ()
        Left problem -> throwIO problem
        Right entry -> do
          when (isSymbolicLink entry) (refuseEscape ("cache path is a symbolic link: " ++ path))
          ensure (isDirectory entry) ("cache path is not a directory: " ++ path)
          go path rest

-- | Admit an existing directory below an owned parent. Missing components report
-- absence; a symbolic link refuses the call.
admitDirectory :: OwnedPath -> [FilePath] -> IO (Maybe OwnedPath)
admitDirectory parent components = do
  present <- go (ownedPath (rootPath (ownedCacheRoot parent))) (ownedRelative parent ++ components)
  pure (if present then Just (ownedChild parent components) else Nothing)
  where
    go _ [] = pure True
    go base (component : rest) = do
      let path = base </> component
      status <- tryIOError (getSymbolicLinkStatus path)
      case status of
        Left problem | isDoesNotExistError problem -> pure False
        Left problem -> throwIO problem
        Right entry -> do
          when (isSymbolicLink entry) (refuseEscape ("cache path is a symbolic link: " ++ path))
          ensure (isDirectory entry) ("cache path is not a directory: " ++ path)
          go path rest

-- | Admit or create a directory below an owned parent. Symbolic links are
-- refused before and after creation, and the resolved path must stay under the
-- canonical root.
ownedDirectory :: OwnedPath -> [FilePath] -> IO OwnedPath
ownedDirectory parent components = do
  let root = ownedCacheRoot parent
      full = ownedRelative parent ++ components
  admitComponents (ownedPath (rootPath root)) full
  let target = ownedChild parent components
  createDirectoryIfMissing True (ownedPath target)
  admitComponents (ownedPath (rootPath root)) full
  resolved <- canonicalizePath (ownedPath target)
  when (not (withinRoot root resolved))
    (refuseEscape ("cache path resolves outside its root: " ++ resolved))
  pure target

canonicalRoot :: FilePath -> IO CacheRoot
canonicalRoot path = do
  createDirectoryIfMissing True path
  CacheRoot <$> canonicalizePath path

requireDirectory :: OwnedPath -> [FilePath] -> IO OwnedPath
requireDirectory parent components =
  admitDirectory parent components >>= maybe (failH "cache directory is missing") pure

ownedFilePresent :: OwnedPath -> FilePath -> IO Bool
ownedFilePresent directory name = do
  admitted <- requireDirectory (rootPath (ownedCacheRoot directory)) (ownedRelative directory)
  let path = ownedPath admitted </> name
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left problem | isDoesNotExistError problem -> pure False
    Left problem -> throwIO problem
    Right entry -> do
      when (isSymbolicLink entry) (refuseEscape ("cache file is a symbolic link: " ++ path))
      pure True

readOwnedRegular :: OwnedPath -> FilePath -> Int -> IO B.ByteString
readOwnedRegular directory name limit = do
  _ <- ownedFilePresent directory name
  readRegularWith (pure ()) True limit (ownedPath directory </> name)

cacheVersion :: String
cacheVersion = "cached-native-batch-v1"

manifestLimit :: Int
manifestLimit = 64 * 1024 * 1024

isDigestText :: String -> Bool
isDigestText text = length text == 64 && all (\c -> c >= '0' && c <= '9' || c >= 'a' && c <= 'f') text

requireKey :: FilePath -> IO ()
requireKey key = ensure (isDigestText key) ("cache entry is outside the digest namespace: " ++ key)

verifyManifestOwnership :: OwnedPath -> FilePath -> IO ()
verifyManifestOwnership entry key = do
  manifest <- jsonRead =<< readOwnedRegular entry "manifest.json" manifestLimit
  _ <- integer (get manifest "schema_version") 1 1 "cache manifest schema version"
  ensure (str (get manifest "kind") == cacheVersion) "cache manifest kind differs"
  ensure (str (get manifest "key") == key) "cache manifest key differs from its directory"

openLock :: FilePath -> IO Fd
openLock path = do
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left problem | isDoesNotExistError problem -> pure ()
    Left problem -> throwIO problem
    Right entry -> when (isSymbolicLink entry) (refuseEscape ("cache lock is a symbolic link: " ++ path))
  fd <- openFd path ReadWrite defaultFileFlags {creat = Just 0o600}
  setFdOption fd CloseOnExec True `onException` closeFd fd
  pure fd

openFlight :: CacheRoot -> FilePath -> IO Fd
openFlight root name = do
  requireKey name
  directory <- ownedDirectory (rootPath root) ["flights"]
  openLock (ownedPath directory </> name)

tryLock :: String -> Fd -> IO Bool
tryLock label (Fd descriptor) = do
  result <- flock descriptor 6
  if result == 0 then pure True else do
    problem <- getErrno
    if problem == eAGAIN || problem == eWOULDBLOCK
      then pure False
      else throwErrno label

waitLock :: String -> Fd -> IO ()
waitLock label fd = do
  acquired <- tryLock label fd
  if acquired then pure () else threadDelay 10000 >> waitLock label fd

withCacheFlight :: CacheRoot -> FilePath -> IO a -> IO a
withCacheFlight root name action =
  bracket (openFlight root name) closeFd $ \fd -> waitLock "native cache flock" fd >> action

-- A publisher holds its own flight before attempting the prune lock.
-- Maintenance must never wait for a candidate flight while holding that lock.
tryCacheFlight :: CacheRoot -> FilePath -> IO a -> IO (Maybe a)
tryCacheFlight root name action =
  bracket (openFlight root name) closeFd $ \fd -> do
    acquired <- tryLock "native cache flock" fd
    if acquired then Just <$> action else pure Nothing

newtype MaintenanceInterval = MaintenanceInterval POSIXTime

data MaintenanceResult
  = MaintenanceSkipped
  | MaintenanceComplete
  | MaintenanceDeferred StorageBytes
  | MaintenanceUnmeasured String
  deriving (Eq, Show)

touchManifest :: OwnedPath -> IO ()
touchManifest entry = do
  let path = ownedPath entry </> "manifest.json"
  status <- getSymbolicLinkStatus path
  when (isSymbolicLink status) (refuseEscape ("cache file is a symbolic link: " ++ path))
  now <- getPOSIXTime
  setFileTimesHiRes path now now

data CacheEntry = CacheEntry
  { prunedName :: FilePath
  , prunedBytes :: StorageBytes
  , prunedModified :: POSIXTime
  } deriving (Eq)

zeroBytes :: StorageBytes
zeroBytes = StorageBytes 0

addBytes :: StorageBytes -> StorageBytes -> StorageBytes
addBytes (StorageBytes left) (StorageBytes right) = StorageBytes (left + right)

subtractBytes :: StorageBytes -> StorageBytes -> StorageBytes
subtractBytes (StorageBytes left) (StorageBytes right) = StorageBytes (left - right)

withRootLock :: CacheRoot -> (OwnedPath -> IO a) -> IO a
withRootLock root action = do
  version <- ownedDirectory (rootPath root) ["v1"]
  bracket (openLock (ownedPath version </> ".prune-lock")) closeFd $ \fd ->
    waitLock "native cache prune flock" fd >> action version

-- Publish under the same lock as the completed byte accounting. The caller
-- holds its key flight; reports and attempt contents were prepared beforehand.
publishPrepared :: CacheRoot -> MaintenanceInterval -> StorageBytes -> FilePath -> OwnedPath -> IO (Bool, MaintenanceResult)
publishPrepared root interval budget key temporary = do
  requireKey key
  ensure (ownedCacheRoot temporary == root) "cache attempt belongs to another root"
  leaf <- case ownedRelative temporary of
    ["v1", "tmp", name]
      | not (null name) && isValid name && takeFileName name == name && name /= "." && name /= ".." -> pure name
    _ -> failH "cache attempt is not a direct child of v1/tmp"
  withRootLock root $ \version -> do
    attempt <- requireDirectory version ["tmp", leaf]
    verifyManifestOwnership attempt key
    existing <- admitDirectory version [key]
    case existing of
      Just _ -> pure (False, MaintenanceSkipped)
      Nothing -> do
        recent <- recentStamp version interval
        invalidateStamp version
        let final = ownedPath version </> key
        result <- try (renameDirectory (ownedPath attempt) final)
        case result of
          Left (problem :: IOException) -> do
            present <- admitDirectory version [key]
            case present of
              Just _ -> pure (False, MaintenanceSkipped)
              Nothing -> throwIO problem
          Right () -> do
            measured <- measureMaintenance $ do
              case recent of
                Nothing -> pruneMeasured root version budget key
                Just (previous, sampledAt) -> do
                  added <- prunedBytes <$> prunedEntry version key
                  let total = addBytes previous added
                  if total <= budget
                    then writeStamp version total sampledAt >> pure MaintenanceComplete
                    else pruneMeasured root version budget key
            pure (True, measured)

quarantineEntry :: CacheRoot -> FilePath -> IO ()
quarantineEntry root key = do
  requireKey key
  withRootLock root $ \version -> do
    destinationRoot <- ownedDirectory version ["quarantine"]
    entry <- admitDirectory version [key]
    case entry of
      Nothing -> pure ()
      Just ownedEntry -> do
        invalidateStamp version
        pid <- getProcessID
        stamp <- getMonotonicTimeNSec
        let destination = ownedPath destinationRoot </> (key ++ "-" ++ show pid ++ "-" ++ show stamp)
        renameDirectory (ownedPath ownedEntry) destination `catch` \(_ :: IOException) -> pure ()

pruneCacheRoot :: CacheRoot -> MaintenanceInterval -> StorageBytes -> FilePath -> IO MaintenanceResult
pruneCacheRoot root interval budget publishedKey = do
  requireKey publishedKey
  version <- ownedDirectory (rootPath root) ["v1"]
  bracket (openLock (ownedPath version </> ".prune-lock")) closeFd $ \fd -> do
    acquired <- tryLock "native cache prune flock" fd
    if not acquired then pure MaintenanceSkipped else measureMaintenance $ do
      recent <- recentStamp version interval
      case recent of
        Just (previous, _) | previous <= budget -> pure MaintenanceSkipped
        _ -> invalidateStamp version >> pruneMeasured root version budget publishedKey

measureMaintenance :: IO MaintenanceResult -> IO MaintenanceResult
measureMaintenance action =
  (action `catch` \(problem :: IOException) -> pure (MaintenanceUnmeasured (show problem)))
    `catch` \(problem :: CacheEscape) -> pure (MaintenanceUnmeasured (show problem))

pruneMeasured :: CacheRoot -> OwnedPath -> StorageBytes -> FilePath -> IO MaintenanceResult
pruneMeasured root version budget publishedKey = do
  entries <- prunedEntries version
  remaining <- evictEntries root version budget
    (foldr (addBytes . prunedBytes) zeroBytes entries)
    [ item
    | item <- sortOn (\entry -> (prunedModified entry, prunedName entry)) entries
    , prunedName item /= publishedKey
    ]
  if remaining <= budget then do
    now <- getPOSIXTime
    writeStamp version remaining now
    pure MaintenanceComplete
  else pure (MaintenanceDeferred remaining)

recentStamp :: OwnedPath -> MaintenanceInterval -> IO (Maybe (StorageBytes, POSIXTime))
recentStamp version (MaintenanceInterval interval)
  | interval <= 0 = pure Nothing
  | otherwise = do
      let path = ownedPath version </> ".prune-stamp"
      now <- getPOSIXTime
      status <- tryIOError (getSymbolicLinkStatus path)
      case status of
        Left problem | isDoesNotExistError problem -> pure Nothing
        Left problem -> throwIO problem
        Right entry -> do
          when (isSymbolicLink entry) (refuseEscape ("cache file is a symbolic link: " ++ path))
          let sampledAt = modificationTimeHiRes entry
          if now - sampledAt >= interval then pure Nothing else do
            content <- try (readOwnedRegular version ".prune-stamp" 128)
            pure $ case content of
              Left (_ :: IOException) -> Nothing
              Right bytes -> case BC.readInteger bytes of
                Just (total, ending) | total >= 0 && ending == B.singleton 10 -> Just (StorageBytes total, sampledAt)
                _ -> Nothing

invalidateStamp :: OwnedPath -> IO ()
invalidateStamp version = do
  let path = ownedPath version </> ".prune-stamp"
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left problem | isDoesNotExistError problem -> pure ()
    Left problem -> throwIO problem
    Right entry -> do
      when (isSymbolicLink entry) (refuseEscape ("cache file is a symbolic link: " ++ path))
      removeFile path

writeStamp :: OwnedPath -> StorageBytes -> POSIXTime -> IO ()
writeStamp version (StorageBytes bytes) sampledAt =
  bracketOnError
    (openBinaryTempFile (ownedPath version) ".prune-stamp-")
    (\(path, handle) -> do
      hClose handle `catch` \(_ :: IOException) -> pure ()
      removeFile path `catch` \(_ :: IOException) -> pure ())
    (\(path, handle) -> do
      B.hPut handle (BC.pack (show bytes ++ "\n"))
      hClose handle
      setFileTimesHiRes path sampledAt sampledAt
      renameFile path (ownedPath version </> ".prune-stamp"))

prunedEntries :: OwnedPath -> IO [CacheEntry]
prunedEntries version = do
  names <- listDirectory (ownedPath version)
  forM [name | name <- names, not (cacheMetadata name)] (prunedEntry version)
  where
    cacheMetadata name =
      name `elem` ["tmp", "quarantine", ".prune-lock", ".prune-stamp"] || ".prune-stamp-" `isPrefixOf` name

prunedEntry :: OwnedPath -> FilePath -> IO CacheEntry
prunedEntry version name = do
  requireKey name
  entry <- requireDirectory version [name]
  let path = ownedPath entry
  verifyManifestOwnership entry name
  manifest <- getSymbolicLinkStatus (path </> "manifest.json")
  bytes <- measureEntry path
  pure (CacheEntry name bytes (modificationTimeHiRes manifest))

measureEntry :: FilePath -> IO StorageBytes
measureEntry path = do
  entry <- getSymbolicLinkStatus path
  if isDirectory entry then do
    names <- listDirectory path
    foldr addBytes zeroBytes <$> mapM (measureEntry . (path </>)) names
  else if isRegularFile entry
    then pure (StorageBytes (fromIntegral (fileSize entry)))
    else failH ("cache entry contains a nonregular file: " ++ path)

evictEntries :: CacheRoot -> OwnedPath -> StorageBytes -> StorageBytes -> [CacheEntry] -> IO StorageBytes
evictEntries root version budget total candidates
  | total <= budget = pure total
  | otherwise = case candidates of
      [] -> pure total
      candidate : rest -> do
        result <- tryCacheFlight root (prunedName candidate) $ do
          found <- prunedEntry version (prunedName candidate)
          let withoutCandidate = subtractBytes total (prunedBytes candidate)
              adjusted = addBytes withoutCandidate (prunedBytes found)
          -- A refreshed or replaced entry is no longer the observed LRU candidate.
          if found /= candidate || adjusted <= budget then pure adjusted else do
            moved <- moveEntryToTmp version (prunedName candidate)
            case moved of
              Just destination -> do
                removeDirectoryRecursive destination `catch` \(_ :: IOException) -> pure ()
                pure withoutCandidate
              Nothing -> pure adjusted
        evictEntries root version budget (maybe total id result) rest

moveEntryToTmp :: OwnedPath -> FilePath -> IO (Maybe FilePath)
moveEntryToTmp version name = do
  temporary <- ownedDirectory version ["tmp"]
  pid <- getProcessID
  stamp <- getMonotonicTimeNSec
  let attempt index = do
        let destination =
              ownedPath temporary
                </> (name ++ "-" ++ show pid ++ "-" ++ show stamp ++ "-" ++ show index)
        result <- tryIOError (renameDirectory (ownedPath version </> name) destination)
        case result of
          Right () -> pure (Just destination)
          Left problem
            | isAlreadyExistsError problem && index < 100 -> attempt (index + 1)
            | otherwise -> pure Nothing
  attempt (0 :: Int)
