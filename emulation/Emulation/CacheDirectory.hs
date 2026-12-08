{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE ForeignFunctionInterface #-}
module Emulation.CacheDirectory
  ( CacheRoot (..)
  , OwnedPath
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
  , MaintenanceInterval (..)
  , touchManifest
  , pruneCacheRoot
  ) where

import Control.Exception (Exception, IOException, bracket, catch, onException, throwIO)
import Control.Monad (forM, unless, when)
import qualified Data.ByteString as B
import Data.List (isPrefixOf, sortOn)
import Data.Maybe (catMaybes)
import Data.Time.Clock.POSIX (POSIXTime, getPOSIXTime)
import Foreign.C.Error (eAGAIN, eWOULDBLOCK, getErrno, throwErrno)
import Foreign.C.Types (CInt (..))
import GHC.Clock (getMonotonicTimeNSec)
import FujiAF.Host (ensure, failH, readRegularWith)
import FujiAF.StorageBudget (StorageBytes (..))
import System.Directory (canonicalizePath, createDirectoryIfMissing, listDirectory, removeDirectoryRecursive, renameDirectory)
import System.FilePath (addTrailingPathSeparator, (</>))
import System.IO.Error (isAlreadyExistsError, isDoesNotExistError, tryIOError)
import System.Posix.Files (fileSize, getSymbolicLinkStatus, isDirectory, isRegularFile, isSymbolicLink, modificationTimeHiRes, setFileTimesHiRes)
import System.Posix.IO (FdOption (CloseOnExec), OpenFileFlags (creat), OpenMode (ReadWrite), closeFd, defaultFileFlags, openFd, setFdOption)
import System.Posix.Process (getProcessID)
import System.Posix.Types (Fd (..))

foreign import ccall unsafe "flock" flock :: CInt -> CInt -> IO CInt

-- | The caller-selected cache root, resolved once so an intentional alias (a
-- symlinked cache directory) keeps working while everything below it is owned.
newtype CacheRoot = CacheRoot FilePath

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

-- | A cache-owned path that would resolve outside the canonical root. The call
-- refuses rather than following the link, so no outside path is read, written,
-- renamed or quarantined.
newtype CacheEscape = CacheEscape String
  deriving (Show)

instance Exception CacheEscape

refuseEscape :: String -> IO a
refuseEscape = throwIO . CacheEscape

withinRoot :: CacheRoot -> FilePath -> Bool
withinRoot (CacheRoot base) resolved =
  resolved == base || addTrailingPathSeparator base `isPrefixOf` resolved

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

newtype MaintenanceInterval = MaintenanceInterval POSIXTime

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
  }

zeroBytes :: StorageBytes
zeroBytes = StorageBytes 0

addBytes :: StorageBytes -> StorageBytes -> StorageBytes
addBytes (StorageBytes left) (StorageBytes right) = StorageBytes (left + right)

subtractBytes :: StorageBytes -> StorageBytes -> StorageBytes
subtractBytes (StorageBytes left) (StorageBytes right) = StorageBytes (left - right)

pruneCacheRoot :: CacheRoot -> MaintenanceInterval -> StorageBytes -> FilePath -> IO ()
pruneCacheRoot root interval budget publishedKey = do
  version <- ownedDirectory (rootPath root) ["v1"]
  fd@(Fd descriptor) <- openPruneLock version
  bracket (pure fd) closeFd $ \_ -> do
    result <- flock descriptor 6
    if result /= 0
      then do
        problem <- getErrno
        if problem == eAGAIN || problem == eWOULDBLOCK
          then pure ()
          else throwErrno "native cache prune flock"
      else do
        recent <- stampRecent version interval
        unless recent $ do
          entries <- prunedEntries version
          evictEntries
            version
            budget
            (foldr (addBytes . prunedBytes) zeroBytes entries)
            [ item
            | item <- sortOn (\entry -> (prunedModified entry, prunedName entry)) entries
            , prunedName item /= publishedKey
            ]
          writeStamp version

openPruneLock :: OwnedPath -> IO Fd
openPruneLock version = do
  let path = ownedPath version </> ".prune-lock"
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left problem | isDoesNotExistError problem -> pure ()
    Left problem -> throwIO problem
    Right entry -> when (isSymbolicLink entry) (refuseEscape ("cache lock is a symbolic link: " ++ path))
  fd <- openFd path ReadWrite defaultFileFlags {creat = Just 0o600}
  setFdOption fd CloseOnExec True `onException` closeFd fd
  pure fd

stampRecent :: OwnedPath -> MaintenanceInterval -> IO Bool
stampRecent version (MaintenanceInterval interval)
  | interval <= 0 = pure False
  | otherwise = do
      let path = ownedPath version </> ".prune-stamp"
      now <- getPOSIXTime
      status <- tryIOError (getSymbolicLinkStatus path)
      case status of
        Left problem | isDoesNotExistError problem -> pure False
        Left problem -> throwIO problem
        Right entry -> do
          when (isSymbolicLink entry) (refuseEscape ("cache file is a symbolic link: " ++ path))
          pure (now - modificationTimeHiRes entry < interval)

writeStamp :: OwnedPath -> IO ()
writeStamp version = do
  let path = ownedPath version </> ".prune-stamp"
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left problem | isDoesNotExistError problem -> pure ()
    Left problem -> throwIO problem
    Right entry -> when (isSymbolicLink entry) (refuseEscape ("cache file is a symbolic link: " ++ path))
  B.writeFile path B.empty
  now <- getPOSIXTime
  setFileTimesHiRes path now now

prunedEntries :: OwnedPath -> IO [CacheEntry]
prunedEntries version = do
  names <- listDirectory (ownedPath version)
  fmap catMaybes . forM names $ \name ->
    if name == "tmp" || name == "quarantine" || "." `isPrefixOf` name
      then pure Nothing
      else do
        let path = ownedPath version </> name
        status <- tryIOError (getSymbolicLinkStatus path)
        case status of
          Right entry | isDirectory entry -> do
            manifest <- tryIOError (getSymbolicLinkStatus (path </> "manifest.json"))
            case manifest of
              Right found | isRegularFile found && not (isSymbolicLink found) -> do
                bytes <- measureEntry path
                pure (Just (CacheEntry name bytes (modificationTimeHiRes found)))
              _ -> pure Nothing
          _ -> pure Nothing

measureEntry :: FilePath -> IO StorageBytes
measureEntry path = do
  status <- tryIOError (getSymbolicLinkStatus path)
  case status of
    Left _ -> pure zeroBytes
    Right entry
      | isDirectory entry -> do
          names <- tryIOError (listDirectory path)
          case names of
            Left _ -> pure zeroBytes
            Right children -> foldr addBytes zeroBytes <$> mapM (measureEntry . (path </>)) children
      | isRegularFile entry -> pure (StorageBytes (fromIntegral (fileSize entry)))
      | otherwise -> pure zeroBytes

evictEntries :: OwnedPath -> StorageBytes -> StorageBytes -> [CacheEntry] -> IO ()
evictEntries version budget total candidates
  | total <= budget = pure ()
  | otherwise = case candidates of
      [] -> pure ()
      candidate : rest -> do
        moved <- moveEntryToTmp version (prunedName candidate)
        case moved of
          Just destination -> removeDirectoryRecursive destination `catch` \(_ :: IOException) -> pure ()
          Nothing -> pure ()
        let remaining = case moved of
              Just _ -> subtractBytes total (prunedBytes candidate)
              Nothing -> total
        evictEntries version budget remaining rest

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
