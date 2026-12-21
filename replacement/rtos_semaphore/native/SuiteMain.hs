{-# LANGUAGE OverloadedStrings #-}

-- | Runs the semaphore family cases in both entry domains against the stock loaders and the owned
-- stage bins, through the cached native batch, and writes a terminal JSON.
module Main (main) where

import Control.Monad (forM_, unless, when)
import Data.Aeson (object, (.=), encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Maybe (isJust)
import Data.List (intercalate, sort)
import Data.Word (Word32)
import Numeric (readHex)
import Emulation.CachedNativeBatch (defaultNativeCacheRoot)
import Emulation.Sha256 (sha256File, sha256Hex)
import Emulation.SuiteAudit (word32Hex)
import FujiAF.Host (failH)
import FujiAF.StorageBudget (checkStorageBudget)
import FujiModNativePaths (fujimodNativeCase)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import System.Environment (getArgs, getExecutablePath)
import System.Exit (exitFailure)
import System.FilePath ((</>), takeDirectory)
import qualified Replacement.RtosPlatform.Aggregate as Agg
import Replacement.RtosSemaphore.Oracle (Domain (..), Image (..), Run (..), Staged (..), extents, parseFacts, runCases, runControls, runDomain, runFamily, runReuse)

main :: IO ()
main = do
  arguments <- getArgs
  runner <- case dropWhile (/= "--runner") arguments of
    [] -> pure fujimodNativeCase
    [_] -> failH "--runner needs a value"
    _ : value : _ -> makeAbsolute value
  cacheRoot <- maybe defaultNativeCacheRoot id <$> optional "--cache-root"
  layoutPath <- required "--layout"
  loaderA <- required "--loader-a"
  loaderB <- required "--loader-b"
  -- K3: the owned role boots the staged FFBOOT's loader A with its bank body, named by the K3 link symbols.
  -- Loader B is stock in K3 and is not run.
  stagedFfboot <- optional "--staged-ffboot"
  stagedSymbols <- optional "--staged-symbols"
  helperSymbols <- optional "--staged-helper-symbols"
  let staged = isJust stagedFfboot
  ownedA <- maybe (required "--owned-a-bin") pure stagedFfboot
  ownedB <- if staged then pure loaderB else required "--owned-b-bin"
  symbolsAPath <- optional "--symbols-a"
  symbolsBPath <- optional "--symbols-b"
  placementsAPath <- optional "--placements-a"
  placementsBPath <- optional "--placements-b"
  carriersPath <- optional "--carriers"
  wrongAPath <- optional "--wrong-a-bin"
  wrongBPath <- optional "--wrong-b-bin"
  wrongSymbolsAPath <- optional "--wrong-a-symbols"
  wrongSymbolsBPath <- optional "--wrong-b-symbols"
  wrongPlacementsAPath <- optional "--wrong-a-placements"
  wrongPlacementsBPath <- optional "--wrong-b-placements"
  resultsPath <- required "--results"
  facts <- either fail pure . parseFacts =<< B.readFile layoutPath
  loaderABytes <- B.readFile loaderA
  loaderBBytes <- B.readFile loaderB
  ownedABytes <- B.readFile ownedA
  ownedBBytes <- B.readFile ownedB
  symbolsA <- traverse (readSymbols) symbolsAPath
  symbolsB <- traverse (readSymbols) symbolsBPath
  placementsA <- traverse readPlacements placementsAPath
  placementsB <- traverse readPlacements placementsBPath
  carriers <- traverse readCarriers carriersPath
  wrongABytes <- traverse B.readFile wrongAPath
  wrongBBytes <- traverse B.readFile wrongBPath
  wrongSymbolsA <- traverse readSymbols wrongSymbolsAPath
  wrongSymbolsB <- traverse readSymbols wrongSymbolsBPath
  wrongPlacementsA <- traverse readPlacements wrongPlacementsAPath
  wrongPlacementsB <- traverse readPlacements wrongPlacementsBPath
  let wrongInputs = [fmap (const ()) wrongAPath, fmap (const ()) wrongBPath, fmap (const ()) wrongSymbolsAPath,
                     fmap (const ()) wrongSymbolsBPath, fmap (const ()) wrongPlacementsAPath, fmap (const ()) wrongPlacementsBPath]
  when (any isJust wrongInputs) $
    unless (all isJust wrongInputs) (failH "the wrong variant needs --wrong-a-bin, --wrong-a-symbols, --wrong-a-placements, --wrong-b-bin, --wrong-b-symbols and --wrong-b-placements")
  forM_ [symbolsA, symbolsB] $ \selected ->
    when (maybe False (const True) selected && maybe True (const False) carriers)
      (failH "--carriers is required with --symbols-a or --symbols-b")
  bank <- if any isJust [symbolsAPath, symbolsBPath, wrongSymbolsAPath, wrongSymbolsBPath]
    then Just <$> readBank "--bank-body" "--bank-symbols"
    else pure Nothing
  wrongBankPath <- optional "--wrong-bank-body"
  wrongBankSymbols <- optional "--wrong-bank-symbols"
  wrongBank <- case (wrongBankPath, wrongBankSymbols) of
    (Just _, Just _) -> Just <$> readBank "--wrong-bank-body" "--wrong-bank-symbols"
    (Nothing, Nothing) -> pure bank
    _ -> failH "the wrong bank requires both --wrong-bank-body and --wrong-bank-symbols"
  executableDigest <- sha256Hex <$> (sha256File =<< getExecutablePath)
  runnerDigest <- sha256Hex <$> sha256File runner
  loaderDigestA <- sha256Hex <$> sha256File loaderA
  loaderDigestB <- sha256Hex <$> sha256File loaderB
  ownedDigestA <- sha256Hex <$> sha256File ownedA
  ownedDigestB <- sha256Hex <$> sha256File ownedB
  layoutDigest <- sha256Hex <$> sha256File layoutPath
  symbolsDigestA <- traverse (fmap sha256Hex . sha256File) symbolsAPath
  symbolsDigestB <- traverse (fmap sha256Hex . sha256File) symbolsBPath
  placementsDigestA <- traverse (fmap sha256Hex . sha256File) placementsAPath
  placementsDigestB <- traverse (fmap sha256Hex . sha256File) placementsBPath
  wrongDigestA <- traverse (fmap sha256Hex . sha256File) (if isJust wrongBankPath then wrongBankPath else wrongAPath)
  wrongDigestB <- traverse (fmap sha256Hex . sha256File) (if isJust wrongBankPath then wrongBankPath else wrongBPath)
  checkStorageBudget (takeDirectory resultsPath)
  createDirectoryIfMissing True cacheRoot
  stagedTable <- traverse readFile stagedSymbols
  helperTable <- traverse readFile helperSymbols
  stagedA <- case (stagedFfboot, stagedTable) of
    (Just _, Just table) -> do
      -- K7b: `--staged-lifecycle-symbols` adds K7b's entry veneers and bank body.
      lifecycleTable <- traverse readFile =<< optional "--staged-lifecycle-symbols"
      Just <$> stagedImage ownedABytes table helperTable lifecycleTable
    (Just _, Nothing) -> failH "--staged-ffboot needs --staged-symbols"
    _ -> pure Nothing
  let stockA = Image 0x40000 loaderABytes [] [] [] 0 Nothing Nothing
      stockB = Image 0xd0000 loaderBBytes [] [] [] 0 Nothing Nothing
      ownedAImage = maybe (ownedImage DomainA ownedABytes symbolsA placementsA carriers bank) id stagedA
      ownedBImage = ownedImage DomainB ownedBBytes symbolsB placementsB carriers bank
      wrongAImage = case (wrongABytes, wrongSymbolsA, wrongPlacementsA) of
        (Just bytes, Just symbols, Just placements) -> Just (ownedImage DomainA bytes (Just symbols) (Just placements) carriers wrongBank)
        _ -> Nothing
      wrongBImage = case (wrongBBytes, wrongSymbolsB, wrongPlacementsB) of
        (Just bytes, Just symbols, Just placements) -> Just (ownedImage DomainB bytes (Just symbols) (Just placements) carriers wrongBank)
        _ -> Nothing
  runA <- runFamily runner cacheRoot (takeDirectory resultsPath </> "domain-a") facts DomainA stockA ownedAImage
  runB <- if staged then pure Nothing
    else Just <$> runFamily runner cacheRoot (takeDirectory resultsPath </> "domain-b") facts DomainB stockB ownedBImage
  wrongRunA <- traverse (\image -> runFamily runner cacheRoot (takeDirectory resultsPath </> "wrong-domain-a") facts DomainA stockA image) wrongAImage
  wrongRunB <- traverse (\image -> runFamily runner cacheRoot (takeDirectory resultsPath </> "wrong-domain-b") facts DomainB stockB image) wrongBImage
  let runs = runA : maybe [] pure runB
      wrongRuns = [(DomainA, run) | Just run <- [wrongRunA]] ++ [(DomainB, run) | Just run <- [wrongRunB]]
      requiredVariantCases = ["delete-waiter"]
      variantDiffers (Left _) = True
      variantDiffers (Right differences) = not (null differences)
      variantDiffering run = [name | (name, result) <- runCases run, variantDiffers result]
      variantDetected run = all (`elem` variantDiffering run) requiredVariantCases
      variantRow (domain, run) =
        object
          [ "name" .= ("wrong-variant-pre-correction-" ++ show domain)
          , "domain" .= show domain
          , "image_sha256" .= (if domain == DomainA then wrongDigestA else wrongDigestB)
          , "expected" .= ("the pre-correction release body is reported different: " ++ intercalate ", " requiredVariantCases)
          , "reported" .= variantDetected run
          , "differences" .= variantDiffering run
          , "diagnostic_differences" .= ([] :: [String])
          ]
      failures =
        [(name, message) | run <- runs, (name, Left message) <- runCases run]
          ++ [(name, unlines differences) | run <- runs, (name, Right differences) <- runCases run, not (null differences)]
          ++ [(name, "semantic control did not reject corruption") | run <- runs, (name, False) <- runControls run]
          ++ [(show domain, "the pre-correction wrong variant was not detected")
             | (domain, run) <- wrongRuns, not (variantDetected run)]
      differenceList (Left message) = [message]
      differenceList (Right []) = []
      differenceList (Right differences) = differences
      outcomeText (Left message) = "failed: " ++ message
      outcomeText (Right []) = "ok"
      outcomeText (Right differences) = "failed: " ++ unlines differences
      caseRow run (name, result) = case lookup name (runEvidence run) of
        Just (entry, extent, inside) ->
          object
            [ "id" .= (name ++ "-" ++ show (runDomain run))
            , "domain" .= show (runDomain run)
            , "case" .= name
            , "entry" .= word32Hex entry
            , "extent" .= extent
            , "stock_instructions_inside" .= inside
            , "stock_instructions" .= lookup name (runStockInstructions run)
            , "result" .= outcomeText result
            , "differences" .= differenceList result
            , "diagnostic_differences" .= ([] :: [String])
            ]
        Nothing -> error ("stock evidence is missing for " ++ name)
      cases = concatMap (\run -> map (caseRow run) (runCases run)) runs
      families =
        [ object
            [ "domain" .= show (runDomain run)
            , "family" .= family
            , "cases" .= length [() | (other, _) <- runCases run, familyOf other == family]
            ]
        | run <- runs
        , family <- unique (map (familyOf . fst) (runCases run))
        ]
      reuse =
        [ object ["domain" .= show (runDomain run), "stock" .= show (fst (runReuse run)), "owned" .= show (snd (runReuse run))]
        | run <- runs
        ]
      controls = map variantRow wrongRuns
      observationControls =
        [ object ["name" .= name, "domain" .= show (runDomain run), "reported" .= passed, "expected" .= ("the mutation is reported different" :: String)]
        | run <- runs, (name, passed) <- runControls run
        ]
      inputs =
        object
          [ "loader_a_sha256" .= loaderDigestA
          , "loader_b_sha256" .= loaderDigestB
          , "image_a_sha256" .= ownedDigestA
          , "image_b_sha256" .= ownedDigestB
          , "layout_sha256" .= layoutDigest
          , "symbols_a_sha256" .= symbolsDigestA
          , "symbols_b_sha256" .= symbolsDigestB
          , "placements_a_sha256" .= placementsDigestA
          , "placements_b_sha256" .= placementsDigestB
          , "runner_sha256" .= runnerDigest
          , "suite_sha256" .= executableDigest
          ]
      verdict = if null failures then "passed" else "failed" :: String
      document =
        object
          [ "verdict" .= verdict
          , "cases" .= cases
          , "families" .= families
          , "inputs" .= inputs
          , "controls" .= controls
          , "observation_controls" .= observationControls
          , "reuse" .= reuse
          , "failures" .= length failures
          ]
      judgeReport label domain run loaderDigest imageDigest =
        object
          [ "suite" .= ("rtos-semaphore-" ++ label)
          , "domain" .= show domain
          , "firmware_sha256" .= loaderDigest
          , "owned_sha256" .= imageDigest
          , "inputs" .= inputs
          , "cases" .= map (caseRow run) (runCases run)
          , "controls" .= [row | (variantDomain, variantRun) <- wrongRuns, variantDomain == domain, row <- [variantRow (variantDomain, variantRun)]]
          , "observation_controls" .= [object ["name" .= name, "domain" .= show (runDomain run), "reported" .= passed] | (name, passed) <- runControls run]
          , "failures" .= length failures
          ]
      reportDirectory = takeDirectory resultsPath
  BL.writeFile (reportDirectory </> "judge-report-a.json") (encode (judgeReport "a" DomainA runA loaderDigestA ownedDigestA))
  forM_ runB $ \run ->
    BL.writeFile (reportDirectory </> "judge-report-b.json") (encode (judgeReport "b" DomainB run loaderDigestB ownedDigestB))
  forM_ (zip wrongRuns [wrongDigestA, wrongDigestB]) $ \((domain, run), digest) -> do
    let (label, loaderDigest) = if domain == DomainA then ("a", loaderDigestA) else ("b", loaderDigestB)
    forM_ digest $ \imageDigest ->
      BL.writeFile (reportDirectory </> ("wrong-judge-report-" ++ label ++ ".json"))
        (encode (judgeReport label domain run loaderDigest imageDigest))
  BL.writeFile resultsPath (encode document)
  forM_ runs $ \run -> forM_ (runCases run) $ \(name, result) ->
    putStrLn (show (runDomain run) ++ " " ++ name ++ ": " ++ outcomeText result)
  forM_ failures $ \(name, message) -> putStrLn (name ++ ": " ++ message)
  unless (null failures) exitFailure

unique :: Eq a => [a] -> [a]
unique [] = []
unique (first : rest) = first : unique (filter (/= first) rest)

familyOf :: String -> String
familyOf = takeWhile (/= '-')

-- | The staged loader A's code below its data window at 0x4da80, its entry veneers and its bank body between
-- `__k3_bank_start` and `__k3_bank_end`; with K5's symbols also the five helper entry stubs and their bank body
-- between `__k5_bank_start` and `__k5_bank_end`.
stagedImage :: B.ByteString -> String -> Maybe String -> Maybe String -> IO Image
stagedImage ffboot table helperTable lifecycleTable = do
  let base = 0x40000
      slice :: Word32 -> Word32 -> B.ByteString
      slice address size = B.take (fromIntegral size) (B.drop (fromIntegral address) ffboot)
      rows = [(address, size, symbol) | row <- lines table, [a, s, _, symbol] <- [words row]
             , [(address, "")] <- [readHex a], [(size, "")] <- [readHex s]] :: [(Word32, Word32, String)]
      at name = [address | (address, _, symbol) <- rows, symbol == name]
      veneers = [(address, size) | (address, size, _) <- rows, size > 0, address < 0xb00000]
      runs = [(0x47604, 0xa40), (0x4d2a8, 0xf4)]
  bank <- case (at "__k3_bank_start", at "__k3_bank_end") of
    ([low], [high]) -> pure (Agg.BankImage low (slice low (high - low)))
    _ -> failH "the K3 symbols do not bound one bank body"
  unless (length veneers == 7 && all (\(address, size) -> size == 4 && any (\(lo, width) -> address >= lo && address < lo + width) runs) veneers)
    (failH "the K3 symbols do not name seven entry veneers inside the semaphore runs")
  (lifecycleBank, lifecycleSpans) <- case lifecycleTable of
    Nothing -> pure (Nothing, [])
    Just text -> either failH (\(bank', spans') -> pure (Just bank', spans')) (lifecycleCode ffboot text)
  (stubs, helperRuns, helperBank) <- case helperTable of
    Nothing -> pure ([], [], Nothing)
    Just text -> do
      let helperRows = [(address, size, symbol) | row <- lines text, [a, s, _, symbol] <- [words row]
                       , [(address, "")] <- [readHex a], [(size, "")] <- [readHex s]] :: [(Word32, Word32, String)]
          helperAt name = [address | (address, _, symbol) <- helperRows, symbol == name]
          stubs' = [(address, size) | (address, size, _) <- helperRows, size > 0, address < 0xb00000]
      helperBody <- case (helperAt "__k5_bank_start", helperAt "__k5_bank_end") of
        ([low], [high]) -> pure (Agg.BankImage low (slice low (high - low)))
        _ -> failH "the K5 symbols do not bound one bank body"
      unless (sort (map fst stubs') == [0x444e4, 0x44568, 0x44744, 0x44800, 0x448e4] && all ((== 16) . snd) stubs')
        (failH "the K5 symbols do not name five 16-byte entry stubs at the helper entries")
      pure (stubs', [(0x444e4, 0x150), (0x44744, 0x27c)], Just helperBody)
  pure (Image base (slice base (0x4da80 - base)) [] [] [] 0 (Just bank) (Just (Staged (veneers ++ stubs ++ lifecycleSpans) (runs ++ helperRuns) helperBank lifecycleBank)))

ownedImage :: Domain -> B.ByteString -> Maybe [Agg.AggregateSymbol] -> Maybe [Agg.SectionPlacement] -> Maybe Agg.CarrierUnion -> Maybe Agg.BankImage -> Image
ownedImage domain bytes Nothing _ _ _ = Image (minimum (map fst (extents domain))) bytes [] [] [] 0 Nothing Nothing
ownedImage domain bytes (Just symbols) placements carriers bank =
  let image = either error id (Agg.aggregateImage symbols bytes)
      union = maybe (error ("carrier extents are missing for " ++ show domain)) id carriers
      fixed = maybe (error ("the fixed bank is missing for " ++ show domain)) id bank
      extents' = case domain of
        DomainA -> Agg.carrierExtentsA union
        DomainB -> Agg.carrierExtentsB union
      selected = [(lo, hi - lo) | (lo, hi) <- extents']
   in Image (Agg.imageBase image) (Agg.imageBytes image) symbols (maybe [] id placements) selected (Agg.carrierFill union) (Just fixed) Nothing

-- | The fixed bank that bank-bodied entry veneers branch into.
readBank :: String -> String -> IO Agg.BankImage
readBank bodyFlag symbolsFlag = do
  body <- B.readFile =<< required bodyFlag
  symbols <- B.readFile =<< required symbolsFlag
  either failH pure (Agg.parseBankImage symbols body)

readSymbols :: FilePath -> IO [Agg.AggregateSymbol]
readSymbols path = either fail pure . Agg.parseAggregateSymbols =<< B.readFile path

readPlacements :: FilePath -> IO [Agg.SectionPlacement]
readPlacements path = either fail pure . Agg.parsePlacements =<< B.readFile path

readCarriers :: FilePath -> IO Agg.CarrierUnion
readCarriers path = either fail pure . Agg.parseCarrierUnion =<< B.readFile path

optional :: String -> IO (Maybe FilePath)
optional flag = do
  arguments <- getArgs
  case dropWhile (/= flag) arguments of
    [] -> pure Nothing
    [_] -> failH (flag ++ " needs a value")
    _ : value : _ -> Just <$> makeAbsolute value

required :: String -> IO FilePath
required flag = do
  arguments <- getArgs
  case dropWhile (/= flag) arguments of
    [] -> failH (flag ++ " is required")
    [_] -> failH (flag ++ " needs a value")
    _ : value : _ -> pure value

-- | K7b's bank body between `__k7b_bank_start` and `__k7b_bank_end`, and its code spans: the sized symbols, and each
-- unsized global entry veneer in loader A as 4 bytes.
lifecycleCode :: B.ByteString -> String -> Either String (Agg.BankImage, [(Word32, Word32)])
lifecycleCode ffboot table = do
  let rows = [(address, size, kind, symbol) | row <- lines table, [a, s, kind, symbol] <- [words row]
             , [(address, "")] <- [readHex a], [(size, "")] <- [readHex s]] :: [(Word32, Word32, String, String)]
      at name = [address | (address, _, _, symbol) <- rows, symbol == name]
  (low, high) <- case (at "__k7b_bank_start", at "__k7b_bank_end") of
    ([l], [h]) | l < h -> Right (l, h)
    _ -> Left "the K7b symbols do not bound one bank body"
  Right ( Agg.BankImage low (B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) ffboot))
        , [ (address, if size == 0 then 4 else size) | (address, size, kind, symbol) <- rows, kind `elem` ["T", "t"]
          , take 2 symbol /= "__", size > 0 || address < 0xb00000 ] )
