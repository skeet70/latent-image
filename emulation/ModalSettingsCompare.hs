{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Monad (unless, when)
import Data.Aeson (Value (..), eitherDecodeStrict', encode, object, (.=))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified Data.Text as T
import Emulation.ComposedUnit (ComposedFiles (..), composedSettingsWriters, loadComposedReceipt)
import Emulation.ModalObservation (SettingsReload, SettingsWrite, compareSettingsWrites, completedSettingsWrites, parseRecordedModalBeginRequest, parseSettingsReloads, settingsWritesFrom, settingsWritesJson, stockSettingsReloads, stockSettingsWriters)
import Emulation.ModalWatchStream (readFinalModalWatch)
import Emulation.NoPushSession (checkNoPushResult)
import Emulation.Sha256 (sha256File, sha256Hex)
import Emulation.WatchObservation (WatchRange, fixedWatchRecords, parseFixedWatchObservation, watchLimit, watchRangeBounds)
import Data.Scientific (Scientific, floatingOrInteger)
import Replacement.RuntimeHelpers.CopyRoutine (CopyAccess (..), CopyRoutine (..), copyRoutines)
import System.Directory (doesPathExist)
import System.Environment (getArgs, lookupEnv)
import System.Exit (die, exitFailure)
import System.FilePath (isAbsolute, takeFileName, (</>))

-- | The code a role admits to change a live setting: the stock setter alone, the setter and extents inside the
-- owned package's runtime, or the setter and the composed image's store functions.
data WriterScope = StockSetter | PackageRuntime (Integer, Integer) | ComposedImageStores

data Role = Role
  { roleScope :: WriterScope
  , roleDirectory :: FilePath
  , roleWrites :: [SettingsWrite]
  , roleSettingsWriters :: Value
  , roleWriterBounds :: [(Integer, Integer)]
  , roleSettingsReloads :: Value
  , roleReloadSites :: [SettingsReload]
  , roleCaptures :: [Value]
  , roleKeys :: [Value]
  , roleFinalDigest :: String
  , rolePackage :: Value
  }

main :: IO ()
main = do
  arguments <- getArgs
  (stockPath, ownedPath, outputPath, composed) <- case arguments of
    [stock, owned, output] -> pure (stock, owned, output, Nothing)
    [stock, owned, output, "--composed", dat, elf, publications] -> pure (stock, owned, output, Just (ComposedFiles dat elf publications))
    _ -> die "usage: modal-settings-compare STOCK_RECEIPT_DIRECTORY OWNED_RECEIPT_DIRECTORY NEW_OUTPUT_JSON [--composed DAT ELF PUBLICATIONS]"
  workspace <- lookupEnv "BUILD_WORKSPACE_DIRECTORY"
  let resolve path = if isAbsolute path then path else maybe path (</> path) workspace
  exists <- doesPathExist (resolve outputPath)
  when exists (die "modal-settings-compare: the output path already exists")
  stock <- maybe (loadRole False (resolve stockPath)) (const (loadNoPushRole (resolve stockPath))) composed
    >>= either (die . ("modal-settings-compare: stock: " ++)) pure
  owned <- maybe (loadRole True (resolve ownedPath))
    (\files -> loadComposedRole (files {filesDat = resolve (filesDat files), filesElf = resolve (filesElf files), filesPublications = resolve (filesPublications files)}) (resolve ownedPath))
    composed >>= either (die . ("modal-settings-compare: owned: " ++)) pure
  let outcome = do
        unless (roleReloadSites stock == roleReloadSites owned) (Left "the roles declare different settings reloads")
        sameRoute stock owned
        checkWriterIdentity stock
        checkWriterIdentity owned
        compareSettingsWrites (roleWrites stock) (roleWrites owned)
      side role = object
        [ "receipt" .= roleDirectory role, "watch_final_sha256" .= roleFinalDigest role
        , "settings_writers" .= roleSettingsWriters role, "settings_reloads" .= roleSettingsReloads role
        , "segments" .= object ["captures" .= roleCaptures role, "keys" .= roleKeys role], "owned_package" .= rolePackage role
        , "writes" .= settingsWritesJson (roleWrites role) ]
  B.writeFile (resolve outputPath) (BL.toStrict (encode (object
    [ "schema" .= (1 :: Int), "stock" .= side stock, "owned" .= side owned
    , "equal" .= either (const False) (const True) outcome
    , "problem" .= either Just (const Nothing) outcome ])) <> "\n")
  either (const exitFailure) pure outcome

-- | Both roles pressed the same keys and observed the same menu states.
sameRoute :: Role -> Role -> Either String ()
sameRoute stock owned = unless (roleCaptures stock == roleCaptures owned && roleKeys stock == roleKeys owned)
  (Left "the roles pressed different keys or observed different menu states")

field :: K.Key -> Value -> Either String Value
field key (Object fields) = maybe (Left ("missing " ++ K.toString key)) Right (KM.lookup key fields)
field key _ = Left ("not an object at " ++ K.toString key)

text :: K.Key -> Value -> Either String T.Text
text key value = field key value >>= \entry -> case entry of
  String content -> Right content
  _ -> Left (K.toString key ++ " is not text")

list :: K.Key -> Value -> Either String [Value]
list key value = field key value >>= \entries -> case entries of
  Array items -> Right (foldr (:) [] items)
  _ -> Left (K.toString key ++ " is not a list")

-- | The route a receipt ran: its matched trajectory segments' captures and its session's keys.
route :: Value -> Value -> Either String ([Value], [Value])
route result session = do
  segments <- field "trajectories" result
  case segments of
    Array entries | not (null entries), all (\entry -> field "result" entry == Right (String "matched")) entries -> pure ()
    _ -> Left "the receipt's trajectory segments are absent or unmatched"
  captures <- list "menu_receipts" result >>= traverse (\entry -> do
    label <- field "label" entry
    menu <- field "menu" entry
    pure (object ["label" .= label, "menu" .= menu]))
  keys <- list "key_log" session >>= traverse (field "key")
  pure (captures, keys)

-- | Re-derives one role's settings writes from its request and the final watch its
-- observation receipt binds; the completed lifetime check and every segment must
-- have passed, and the receipt must be the requested role.
loadRole :: Bool -> FilePath -> IO (Either String Role)
loadRole scoped directory = do
  observationBytes <- B.readFile (directory </> "e2e-modal-observation.json")
  resultBytes <- B.readFile (directory </> "e2e-result.json")
  sessionBytes <- B.readFile (directory </> "emulator-session.json")
  let packagePath = directory </> "e2e-modal-owned-package.json"
  packaged <- doesPathExist packagePath
  packageBytes <- if packaged then Just <$> B.readFile packagePath else pure Nothing
  let binding = do
        observation <- eitherDecodeStrict' observationBytes
        result <- eitherDecodeStrict' resultBytes
        problem <- field "observation_error" observation
        unless (problem == Null) (Left "the completed lifetime check did not pass")
        requestValue <- field "request" observation
        request <- parseRecordedModalBeginRequest observation
        ownedExtent <- field "owned" requestValue
        unless ((ownedExtent /= Null) == scoped && packaged == scoped)
          (Left (if scoped then "the receipt is not a scoped owned-package run" else "the receipt is not an unscoped stock run"))
        package <- maybe (Right Null) eitherDecodeStrict' packageBytes
        lifetime <- field "lifetime" requestValue
        writers <- field "settings_writers" lifetime
        writerBounds <- parseExtents writers
        runtime <- field "runtime" lifetime >>= parseExtent
        reloads <- field "settings_reloads" lifetime
        (_, sites) <- settingsReloads lifetime
        finalFile <- field "watch_final_file" observation
        finalName <- text "path" finalFile
        finalDigest <- text "sha256" finalFile
        session <- eitherDecodeStrict' sessionBytes
        (captures, keys) <- route result session
        pure (request, writers, writerBounds, runtime, (reloads, sites), finalName, finalDigest, captures, keys, package)
  case binding of
    Left problem -> pure (Left problem)
    Right (request, writers, writerBounds, runtime, (reloads, sites), finalName, finalDigest, captures, keys, package) -> do
      let finalPath = directory </> takeFileName (T.unpack finalName)
      digest <- sha256Hex <$> sha256File finalPath
      parsed <- readFinalModalWatch finalPath
      pure $ do
        unless (T.unpack finalDigest == digest) (Left "the final watch file differs from its observation binding")
        final <- parsed
        writes <- completedSettingsWrites request final
        pure (Role (if scoped then PackageRuntime runtime else StockSetter) directory writes writers writerBounds reloads sites captures keys digest package)

-- | A document's copy stores and reloads, whose stores must be a declared byte copy's, or the one halfword store that
-- receipts recorded before `settings_copy_stores` name.
settingsReloads :: Value -> Either String ([CopyAccess], [SettingsReload])
settingsReloads value = do
  parsed@(stores, reloads) <- parseSettingsReloads value
  let recorded = [CopyAccess 0x00722134 2]
  unless (null reloads || stores `elem` recorded : map copyStores copyRoutines) (Left "the receipt's settings copy stores are not a declared byte copy's")
  pure parsed

-- | A composed route, whose receipt must bind FILES, with the image's settings writers.
loadComposedRole :: ComposedFiles -> FilePath -> IO (Either String Role)
loadComposedRole files directory = do
  bound <- loadComposedReceipt files directory
  loadWatchRole ComposedImageStores (composedSettingsWriters <$> bound) directory

-- | The stock role's no-push route, whose result must be a qualified no-push session, with the stock setter.
loadNoPushRole :: FilePath -> IO (Either String Role)
loadNoPushRole directory = do
  resultBytes <- B.readFile (directory </> "e2e-result.json")
  loadWatchRole StockSetter (stockSettingsWriters <$ (eitherDecodeStrict' resultBytes >>= checkNoPushResult)) directory

-- | Re-derives a fixed-watch route's settings writes from the live-settings stores and reload-site fetches its execution
-- watch recorded, with WRITERS and the stock reloads.
loadWatchRole :: WriterScope -> Either String [WatchRange] -> FilePath -> IO (Either String Role)
loadWatchRole scope declared directory = do
  let watchPath = directory </> "e2e-execution-watch.json"
  watchBytes <- B.readFile watchPath
  resultBytes <- B.readFile (directory </> "e2e-result.json")
  sessionBytes <- B.readFile (directory </> "emulator-session.json")
  digest <- sha256Hex <$> sha256File watchPath
  pure $ do
    expectedWriters <- declared
    watch <- eitherDecodeStrict' watchBytes
    result <- eitherDecodeStrict' resultBytes
    session <- eitherDecodeStrict' sessionBytes
    problems <- mapM (`field` watch) ["acknowledgement_error", "state_error", "problem", "settings_error"]
    unless (all (== Null) problems) (Left "the route's execution watch did not complete")
    writers <- field "settings_writers" watch
    writerBounds <- parseExtents writers
    unless (writerBounds == [(toInteger low, toInteger high) | (low, high) <- map watchRangeBounds expectedWriters])
      (Left "the receipt's settings writers are not its role's")
    reloads <- field "settings_reloads" watch
    (stores, sites) <- settingsReloads watch
    unless (sites == stockSettingsReloads) (Left "the receipt's settings reloads are not the stock reloads")
    limit <- field "limit" watch >>= integer >>= watchLimit . fromInteger
    final <- field "final_state" watch >>= parseFixedWatchObservation limit
    writes <- settingsWritesFrom expectedWriters stores sites (fixedWatchRecords final)
    (captures, keys) <- route result session
    pure (Role scope directory writes writers writerBounds reloads sites captures keys digest Null)
 where
  integer (Number value) | Just count <- whole value = Right count
  integer _ = Left "the execution watch limit is not an integer"

parseExtent :: Value -> Either String (Integer, Integer)
parseExtent (Array entries) = case foldr (:) [] entries of
  [Number low, Number high]
    | Just low' <- whole low, Just high' <- whole high -> Right (low', high')
  _ -> Left "an extent is not two integers"
parseExtent _ = Left "an extent is not an array"

whole :: Scientific -> Maybe Integer
whole value = case floatingOrInteger value :: Either Double Integer of
  Right integer -> Just integer
  Left _ -> Nothing

parseExtents :: Value -> Either String [(Integer, Integer)]
parseExtents (Array entries) = traverse parseExtent (foldr (:) [] entries)
parseExtents _ = Left "settings writers are not a list"

-- | Each role declares the stock setter it executes; an owned role also declares
-- the storage store extents its package or image exports.
checkWriterIdentity :: Role -> Either String ()
checkWriterIdentity role = case roleScope role of
  StockSetter -> unless (bounds == stockBounds)
    (Left "the stock role's settings writer is not the stock setter")
  PackageRuntime (runtimeLow, runtimeHigh) -> unless (owned && all (\(low, high) -> runtimeLow <= low && low < high && high <= runtimeHigh) ownedBounds)
    (Left "the owned role's settings writers are not the stock setter plus extents inside its image")
  ComposedImageStores -> unless owned
    (Left "the composed role's settings writers are not the stock setter plus its image's store functions")
 where
  bounds = roleWriterBounds role
  stockBounds = [(toInteger low, toInteger high) | (low, high) <- map watchRangeBounds stockSettingsWriters]
  ownedBounds = drop (length stockBounds) bounds
  owned = take (length stockBounds) bounds == stockBounds && not (null ownedBounds)
