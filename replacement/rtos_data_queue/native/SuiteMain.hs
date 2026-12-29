{-# LANGUAGE OverloadedStrings #-}

-- | Runs the data-queue cases in both entry domains against the stock loaders and the owned
-- A32 entries, through the cached native batch, and writes a terminal and review JSON.
module Main (main) where

import Control.Monad (forM_, unless)
import Data.Aeson (object, (.=), encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Word (Word32)
import Data.List (isPrefixOf)
import Data.Maybe (isJust)
import Emulation.CachedNativeBatch (defaultNativeCacheRoot)
import Emulation.NativeObservation (parseWord32)
import Emulation.Sha256 (sha256File, sha256Hex)
import FujiAF.Host (failH)
import FujiAF.StorageBudget (checkStorageBudget)
import Replacement.RtosDataQueue.Layout (parseFacts)
import qualified Replacement.RtosPlatform.Aggregate as Agg
import qualified Replacement.RtosPlatform.Union as Union
import qualified Replacement.RtosOwnFirst.Regions as Regions
import Replacement.RtosDataQueue.Suite (Aggregate (..), CaseRun (..), ControlRun (..), Image (..), Staged (..), runDomain)
import Replacement.RtosOwnFirst.Regions (Domain (..), domainLabel)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath ((</>), takeDirectory)

main :: IO ()
main = do
  runner <- required "--runner" >>= makeAbsolute
  cacheRoot <- maybe defaultNativeCacheRoot id <$> optional "--cache-root"
  layoutPath <- required "--layout"
  loaderA <- required "--loader-a"
  loaderB <- required "--loader-b"
  aggregateABin <- optional "--aggregate-a-bin"
  aggregateASymbols <- optional "--aggregate-a-symbols"
  aggregateBBin <- optional "--aggregate-b-bin"
  aggregateBSymbols <- optional "--aggregate-b-symbols"
  aggregateAPlacements <- optional "--aggregate-a-placements"
  aggregateBPlacements <- optional "--aggregate-b-placements"
  aggregateCarriers <- optional "--aggregate-carriers"
  let aggregateFlags = [aggregateABin, aggregateASymbols, aggregateAPlacements, aggregateBBin, aggregateBSymbols, aggregateBPlacements, aggregateCarriers]
  unless (all (== Nothing) aggregateFlags || all (/= Nothing) aggregateFlags)
    (failH "aggregate mode requires both binary/symbol/placement triples and --aggregate-carriers")
  -- K2: the owned role boots the staged FFBOOT's loader A and its bank body, named by the K2 link symbols.
  -- Loader B is stock in K2 and is not run.
  stagedFfboot <- optional "--staged-ffboot"
  ownedA <- maybe (maybe (required "--owned-a-bin") pure aggregateABin) pure stagedFfboot
  ownedB <- maybe (maybe (required "--owned-b-bin") pure aggregateBBin) pure stagedFfboot
  symbolsAPath <- maybe (required "--owned-a-symbols") pure aggregateASymbols
  symbolsBPath <- case stagedFfboot of
    Just _ -> pure Nothing
    Nothing -> Just <$> maybe (required "--owned-b-symbols") pure aggregateBSymbols
  timerA <- maybe (maybe (required "--timer-a-bin") pure aggregateABin) pure stagedFfboot
  timerB <- maybe (maybe (required "--timer-b-bin") pure aggregateBBin) pure stagedFfboot
  carriers <- traverse (\path -> either (failH . show) pure . Union.parseUnion =<< B.readFile path) aggregateCarriers
  resultsPath <- required "--results"
  reviewPath <- required "--review"
  facts <- either failH pure . parseFacts =<< B.readFile layoutPath
  loaderABytes <- B.readFile loaderA
  loaderBBytes <- B.readFile loaderB
  ownedABytes <- B.readFile ownedA
  ownedBBytes <- B.readFile ownedB
  timerABytes <- B.readFile timerA
  timerBBytes <- B.readFile timerB
  symbolsA <- parseOwnedSymbols symbolsAPath
  symbolsB <- maybe (pure []) parseOwnedSymbols symbolsBPath
  baseA <- ownedBase symbolsAPath
  baseB <- maybe (pure 0xd0000) ownedBase symbolsBPath
  layoutDigest <- sha256File layoutPath
  runnerDigest <- sha256File runner
  loaderADigest <- sha256File loaderA
  loaderBDigest <- sha256File loaderB
  ownedADigest <- sha256File ownedA
  ownedBDigest <- sha256File ownedB
  timerADigest <- sha256File timerA
  timerBDigest <- sha256File timerB
  aggregateABinDigest <- traverse sha256File aggregateABin
  aggregateASymbolsDigest <- traverse sha256File aggregateASymbols
  aggregateAPlacementsDigest <- traverse sha256File aggregateAPlacements
  aggregateBBinDigest <- traverse sha256File aggregateBBin
  aggregateBSymbolsDigest <- traverse sha256File aggregateBSymbols
  aggregateBPlacementsDigest <- traverse sha256File aggregateBPlacements
  aggregateCarriersDigest <- traverse sha256File aggregateCarriers
  unless (sha256Hex loaderADigest == "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882") (failH (loaderA ++ " is not the pinned X-M1 1.50 loader"))
  unless (sha256Hex loaderBDigest == "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec") (failH (loaderB ++ " is not the pinned X-M1 1.50 loader"))
  checkStorageBudget (takeDirectory resultsPath)
  createDirectoryIfMissing True cacheRoot
  createDirectoryIfMissing True (takeDirectory resultsPath)
  createDirectoryIfMissing True (takeDirectory reviewPath)
  stagedBankA <- case stagedFfboot of
    Nothing -> pure Nothing
    Just _ -> do
      low <- symbolAt symbolsAPath "__k2_bank_start"
      high <- symbolAt symbolsAPath "__k2_bank_end"
      pure (Just (Image low (slice ownedABytes low (high - low))))
  let stockA = Image 0x40000 loaderABytes
      stockB = Image 0xd0000 loaderBBytes
      staged = isJust stagedFfboot
      ownedAImage = if staged then Image 0x40000 (slice ownedABytes 0x40000 (fromIntegral (B.length loaderABytes))) else Image baseA ownedABytes
      ownedBImage = if staged then Image 0xd0000 (slice ownedBBytes 0xd0000 (fromIntegral (B.length loaderBBytes))) else Image baseB ownedBBytes
      timerAImage = if staged then Image 0x44a50 (slice timerABytes 0x44a50 0x4dc) else Image 0x44a50 timerABytes
      timerBImage = if staged then Image 0xd4a10 (slice timerBBytes 0xd4a10 0x4dc) else Image 0xd4a10 timerBBytes
  aggregateA <- aggregateOf DomainA carriers aggregateABin aggregateASymbols aggregateAPlacements
  aggregateB <- aggregateOf DomainB carriers aggregateBBin aggregateBSymbols aggregateBPlacements
  helperSymbols <- optional "--staged-helper-symbols"
  helperBankA <- case (stagedFfboot, helperSymbols) of
    (Just _, Just path) -> do
      low <- symbolAt path "__k5_bank_start"
      high <- symbolAt path "__k5_bank_end"
      pure (Just (Image low (slice ownedABytes low (high - low))))
    _ -> pure Nothing
  -- K9: `--staged-scheduler-symbols` (repeated) adds each slice's bank body.
  sliceBanks <- case stagedFfboot of
    Nothing -> pure []
    Just _ -> do
      arguments <- getArgs
      tables <- mapM B.readFile [value | (key, value) <- zip arguments (drop 1 arguments), key == "--staged-scheduler-symbols"]
      either failH pure (mapM (fmap (\(Agg.BankImage at bytes) -> Image at bytes) . Agg.stagedBank ownedABytes) tables)
  let stagedOf bankImage = if staged then Just (Staged bankImage helperBankA sliceBanks) else Nothing
  (runA, controlsA) <- runDomain runner cacheRoot (takeDirectory resultsPath </> "domain-a") facts DomainA aggregateA (stagedOf stagedBankA) stockA ownedAImage timerAImage symbolsA
  (runB, controlsB) <- if staged then pure ([], [])
    else runDomain runner cacheRoot (takeDirectory resultsPath </> "domain-b") facts DomainB aggregateB Nothing stockB ownedBImage timerBImage symbolsB
  let runs = runA ++ runB
      controls = controlsA ++ controlsB
      failures = [(domainLabel (runEntryDomain run), runName run, message) | run <- runs, message <- runDifferences run]
      failedChecks = [(domainLabel (runEntryDomain run), runName run, description) | run <- runs, (description, False) <- runChecks run]
      failedControls = [(domainLabel (controlDomain control), controlCase control, controlName control) | control <- controls, not (controlHolds control)]
      caseValue run =
        object
          [ "domain" .= domainLabel (runEntryDomain run)
          , "case" .= runName run
          , "blocking" .= runBlocking run
          , "differences" .= runDifferences run
          , "reuse" .= show (runReuse run)
          ]
      controlValue control =
        object
          [ "domain" .= domainLabel (controlDomain control)
          , "case" .= controlCase control
          , "control" .= controlName control
          , "baseline" .= controlBaseline control
          , "refused" .= controlRefused control
          , "guard_needed" .= controlGuardNeeded control
          , "holds" .= controlHolds control
          ]
      document =
        object
          [ "schema" .= (1 :: Int)
          , "qualification" .= ("native-subset" :: String)
          , "inputs" .=
              object
                [ "runner" .= runner
                , "runner_sha256" .= sha256Hex runnerDigest
                , "layout_sha256" .= sha256Hex layoutDigest
                , "loader_a_sha256" .= sha256Hex loaderADigest
                , "loader_b_sha256" .= sha256Hex loaderBDigest
                , "owned_a_bin_sha256" .= sha256Hex ownedADigest
                , "owned_b_bin_sha256" .= sha256Hex ownedBDigest
                , "timer_a_bin_sha256" .= sha256Hex timerADigest
                , "timer_b_bin_sha256" .= sha256Hex timerBDigest
                , "aggregate_a_bin_sha256" .= fmap sha256Hex aggregateABinDigest
                , "aggregate_a_symbols_sha256" .= fmap sha256Hex aggregateASymbolsDigest
                , "aggregate_a_placements_sha256" .= fmap sha256Hex aggregateAPlacementsDigest
                , "aggregate_b_bin_sha256" .= fmap sha256Hex aggregateBBinDigest
                , "aggregate_b_symbols_sha256" .= fmap sha256Hex aggregateBSymbolsDigest
                , "aggregate_b_placements_sha256" .= fmap sha256Hex aggregateBPlacementsDigest
                , "aggregate_carriers_sha256" .= fmap sha256Hex aggregateCarriersDigest
                ]
          , "cases" .= map caseValue runs
          , "controls" .= map controlValue controls
          , "case_count" .= length runs
          , "blocking_count" .= length (filter runBlocking runs)
          , "control_count" .= length controls
          , "failures" .= (length failures + length failedChecks + length failedControls)
          ]
      review =
        object
          [ "schema" .= (1 :: Int)
          , "kind" .= ("data-queue-native-review" :: String)
          , "inputs" .= object
              [ "runner" .= runner
              , "runner_sha256" .= sha256Hex runnerDigest
              , "layout" .= layoutPath
              , "loader_a" .= loaderA
              , "loader_b" .= loaderB
              , "owned_a" .= ownedA
              , "owned_b" .= ownedB
              , "timer_a" .= timerA
              , "timer_b" .= timerB
              , "aggregate_a_bin_sha256" .= fmap sha256Hex aggregateABinDigest
              , "aggregate_a_symbols_sha256" .= fmap sha256Hex aggregateASymbolsDigest
              , "aggregate_a_placements_sha256" .= fmap sha256Hex aggregateAPlacementsDigest
              , "aggregate_b_bin_sha256" .= fmap sha256Hex aggregateBBinDigest
              , "aggregate_b_symbols_sha256" .= fmap sha256Hex aggregateBSymbolsDigest
              , "aggregate_b_placements_sha256" .= fmap sha256Hex aggregateBPlacementsDigest
              , "aggregate_carriers_sha256" .= fmap sha256Hex aggregateCarriersDigest
              ]
          , "counterexamples" .=
              [ object ["domain" .= domain, "case" .= name, "difference" .= message]
              | (domain, name, message) <- failures
              ]
          , "controls" .= map controlValue controls
          , "qualification" .= ("native-subset" :: String)
          , "cases" .= map caseValue runs
          , "case_count" .= length runs
          , "blocking_count" .= length (filter runBlocking runs)
          , "control_count" .= length controls
          , "failures" .= (length failures + length failedChecks + length failedControls)
          ]
  BL.writeFile resultsPath (encode document)
  BL.writeFile reviewPath (encode review)
  forM_ runs $ \run -> forM_ (runDifferences run) $ \message ->
    putStrLn (domainLabel (runEntryDomain run) ++ " " ++ runName run ++ ": " ++ message)
  forM_ controls $ \control ->
    putStrLn (domainLabel (controlDomain control) ++ " " ++ controlCase control ++ ": control " ++ controlName control ++ (if controlHolds control then " ok" else " FAILED"))
  forM_ failures $ \(domain, name, message) -> putStrLn (domain ++ " " ++ name ++ ": " ++ message)
  forM_ failedChecks $ \(domain, name, description) -> putStrLn (domain ++ " " ++ name ++ ": check failed: " ++ description)
  forM_ failedControls $ \(domain, name, control) -> putStrLn (domain ++ " " ++ name ++ ": control failed: " ++ control)
  unless (null failures && null failedChecks && null failedControls) exitFailure

aggregateOf :: Domain -> Maybe Union.Union -> Maybe FilePath -> Maybe FilePath -> Maybe FilePath -> IO (Maybe Aggregate)
aggregateOf _ Nothing Nothing Nothing Nothing = pure Nothing
aggregateOf domain (Just union) (Just binPath) (Just symbolsPath) (Just placementsPath) = do
  bytes <- B.readFile binPath
  symbols <- either failH pure . Agg.parseAggregateSymbols =<< B.readFile symbolsPath
  placements <- either failH pure . Agg.parsePlacements =<< B.readFile placementsPath
  image <- either failH pure (Agg.aggregateImage symbols bytes)
  let dm = Union.domainMap union domain
      carriers = map Union.carrierExtent (Union.mapCarriers dm)
      spans = [(Agg.symbolAddress symbol, Agg.symbolSize symbol) | symbol <- symbols]
        ++ [(Agg.placementAddress placement, Agg.placementBytes placement) | placement <- placements, Agg.placementBytes placement > 0]
      contained (address, size) = any (\(Regions.Extent (Regions.GuestAddress low) (Regions.GuestAddress high)) ->
        low <= address && toInteger address + toInteger size <= toInteger high) carriers
  forM_ carriers $ \(Regions.Extent (Regions.GuestAddress low) (Regions.GuestAddress high)) ->
    either failH (const (pure ())) (Agg.sliceAggregate image low (high - low))
  let executable placement = let section = Agg.placementSection placement in section == ".text" || ".text." `isPrefixOf` section
      text = [(Agg.symbolAddress symbol, Agg.symbolSize symbol) | symbol <- symbols]
        ++ [(Agg.placementAddress placement, Agg.placementBytes placement) | placement <- placements, executable placement, Agg.placementBytes placement > 0]
      readonly = [(Agg.placementAddress placement, Agg.placementBytes placement) | placement <- placements, not (executable placement), Agg.placementBytes placement > 0]
      overlaps (left, size) (right, bytes') = toInteger left < toInteger right + toInteger bytes' && toInteger right < toInteger left + toInteger size
  unless (not (null carriers) && not (null placements)) (failH "aggregate mode requires live carriers and placements")
  unless (not (or [overlaps code dat | code <- text, dat <- readonly])) (failH "aggregate executable span overlaps readonly data")
  forM_ spans $ \(address, size) -> either failH (const (pure ())) (Agg.sliceAggregate image address size)
  unless (all contained spans) (failH "aggregate symbol or placement is outside the live carrier union")
  forM_ (Union.mapEntries dm) $ \entry -> do
    _ <- either failH pure (Union.resolveEntryTarget image symbols placements entry)
    pure ()
  pure (Just (Aggregate image symbols placements carriers))
aggregateOf _ _ _ _ _ = failH "incomplete aggregate inputs"

optional :: String -> IO (Maybe FilePath)
optional flag = do
  arguments <- getArgs
  case [value | (key, value) <- zip arguments (drop 1 arguments), key == flag] of
    [] | flag `elem` arguments -> failH (flag ++ " needs a value")
       | otherwise -> pure Nothing
    values -> Just <$> makeAbsolute (last values)

parseOwnedSymbols :: FilePath -> IO [(Word32, Word32)]
parseOwnedSymbols path = do
  rows <- lines <$> readFile path
  pure (concatMap row rows)
  where
    row line = case words line of
      [a, z, kind, _] | kind == "T" || kind == "t" ->
        case (parseWord32 a, parseWord32 z) of
          (Just address, Just size) | size > 0 && address >= 0x40000 -> [(address, size)]
          _ -> []
      _ -> []

slice :: B.ByteString -> Word32 -> Word32 -> B.ByteString
slice bytes address size = B.take (fromIntegral size) (B.drop (fromIntegral address) bytes)

symbolAt :: FilePath -> String -> IO Word32
symbolAt path name = do
  rows <- lines <$> readFile path
  case [address | row <- rows, [a, _, _, symbol] <- [words row], symbol == name, Just address <- [parseWord32 a]] of
    [address] -> pure address
    _ -> failH (path ++ " does not name " ++ name ++ " once")

ownedBase :: FilePath -> IO Word32
ownedBase path = do
  rows <- lines <$> readFile path
  let addresses = [address | row <- rows, Just address <- [rowAddress row], address >= 0x40000, address < 0x01000000]
  case addresses of
    [] -> failH (path ++ " has no owned code symbols")
    _ -> pure (minimum addresses)
  where
    rowAddress row = case words row of
      [a, _, kind, _] | kind == "T" || kind == "t" -> parseWord32 a
      _ -> Nothing

required :: String -> IO FilePath
required flag = do
  arguments <- getArgs
  case [value | (key, value) <- zip arguments (drop 1 arguments), key == flag] of
    [] -> failH (flag ++ " is required")
    values -> pure (last values)
