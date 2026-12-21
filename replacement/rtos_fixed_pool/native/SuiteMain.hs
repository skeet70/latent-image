{-# LANGUAGE OverloadedStrings #-}

-- | Runs the fixed-pool family cases in both entry domains against the stock loaders and the owned
-- stage bins, through the cached native batch, and writes a terminal JSON.
module Main (main) where

import Control.Monad (forM_, unless, when)
import Data.Aeson (object, (.=), encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified Data.Map.Strict as M
import Data.List (intercalate, sort)
import Data.Maybe (isJust)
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
import Replacement.RtosFixedPool.Oracle (Domain (..), Image (..), Run (..), Service (..), Staged (..), bodyRegion, entries, extents, parseFacts, runFamily)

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
  -- K2: the owned role boots the staged FFBOOT's loader A with its bank body, named by the K2 link symbols.
  -- Loader B is stock in K2 and is not run.
  stagedFfboot <- optional "--staged-ffboot"
  let staged = isJust stagedFfboot
      domainB :: IO a -> IO (Maybe a)
      domainB action = if staged then pure Nothing else Just <$> action
  ownedA <- maybe (required "--owned-a-bin") pure stagedFfboot
  ownedB <- domainB (required "--owned-b-bin")
  placementsAPath <- optional "--placements-a"
  placementsBPath <- optional "--placements-b"
  carriersPath <- optional "--carriers"
  symbolsA <- required "--owned-a-symbols"
  symbolsB <- domainB (required "--owned-b-symbols")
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
  ownedBBytes <- traverse B.readFile ownedB
  ownedASymbols <- parseSymbols <$> B.readFile symbolsA
  ownedBSymbols <- traverse (fmap parseSymbols . B.readFile) symbolsB
  checkStorageBudget (takeDirectory resultsPath)
  createDirectoryIfMissing True cacheRoot
  placementsA <- traverse readPlacements placementsAPath
  placementsB <- traverse readPlacements placementsBPath
  carriers <- traverse readCarriers carriersPath
  forM_ [placementsA, placementsB] $ \selected ->
    when (maybe False (const True) selected && maybe True (const False) carriers)
      (failH "--carriers is required with --placements-a or --placements-b")
  bank <- if any isJust [placementsAPath, placementsBPath, wrongPlacementsAPath, wrongPlacementsBPath]
    then Just <$> readBank "--bank-body" "--bank-symbols"
    else pure Nothing
  wrongBankPath <- optional "--wrong-bank-body"
  wrongBankSymbols <- optional "--wrong-bank-symbols"
  wrongBank <- case (wrongBankPath, wrongBankSymbols) of
    (Just _, Just _) -> Just <$> readBank "--wrong-bank-body" "--wrong-bank-symbols"
    (Nothing, Nothing) -> pure bank
    _ -> failH "the wrong bank requires both --wrong-bank-body and --wrong-bank-symbols"
  ownedAImage <- if staged
    then do
      helperTable <- traverse readFile =<< optional "--staged-helper-symbols"
      table <- readFile symbolsA
      -- K7b: `--staged-lifecycle-symbols` adds K7b's entry veneers and bank body.
      lifecycleTable <- traverse readFile =<< optional "--staged-lifecycle-symbols"
      stagedImage ownedABytes loaderABytes ownedASymbols table helperTable lifecycleTable
    else ownedImage DomainA ownedABytes ownedASymbols placementsA carriers bank
  ownedBImage <- case (ownedBBytes, ownedBSymbols) of
    (Just bytes, Just symbols) -> Just <$> ownedImage DomainB bytes symbols placementsB carriers bank
    _ -> pure Nothing
  wrongABytes <- traverse B.readFile wrongAPath
  wrongBBytes <- traverse B.readFile wrongBPath
  wrongSymbolsA <- traverse (fmap parseSymbols . B.readFile) wrongSymbolsAPath
  wrongSymbolsB <- traverse (fmap parseSymbols . B.readFile) wrongSymbolsBPath
  wrongPlacementsA <- traverse readPlacements wrongPlacementsAPath
  wrongPlacementsB <- traverse readPlacements wrongPlacementsBPath
  let wrongInputs = [fmap (const ()) wrongAPath, fmap (const ()) wrongBPath, fmap (const ()) wrongSymbolsAPath,
                     fmap (const ()) wrongSymbolsBPath, fmap (const ()) wrongPlacementsAPath, fmap (const ()) wrongPlacementsBPath]
  when (any isJust wrongInputs) $
    unless (all isJust wrongInputs) (failH "the wrong variant needs --wrong-a-bin, --wrong-a-symbols, --wrong-a-placements, --wrong-b-bin, --wrong-b-symbols and --wrong-b-placements")
  wrongAImage <- case (wrongABytes, wrongSymbolsA, wrongPlacementsA) of
    (Just bytes, Just symbols, Just placements) -> Just <$> ownedImage DomainA bytes symbols (Just placements) carriers wrongBank
    _ -> pure Nothing
  wrongBImage <- case (wrongBBytes, wrongSymbolsB, wrongPlacementsB) of
    (Just bytes, Just symbols, Just placements) -> Just <$> ownedImage DomainB bytes symbols (Just placements) carriers wrongBank
    _ -> pure Nothing
  executableDigest <- sha256Hex <$> (sha256File =<< getExecutablePath)
  runnerDigest <- sha256Hex <$> sha256File runner
  loaderDigestA <- sha256Hex <$> sha256File loaderA
  loaderDigestB <- sha256Hex <$> sha256File loaderB
  ownedDigestA <- sha256Hex <$> sha256File ownedA
  ownedDigestB <- traverse (fmap sha256Hex . sha256File) ownedB
  layoutDigest <- sha256Hex <$> sha256File layoutPath
  symbolsDigestA <- sha256Hex <$> sha256File symbolsA
  symbolsDigestB <- traverse (fmap sha256Hex . sha256File) symbolsB
  placementsDigestA <- traverse (fmap sha256Hex . sha256File) placementsAPath
  placementsDigestB <- traverse (fmap sha256Hex . sha256File) placementsBPath
  wrongDigestA <- traverse (fmap sha256Hex . sha256File) (if isJust wrongBankPath then wrongBankPath else wrongAPath)
  wrongDigestB <- traverse (fmap sha256Hex . sha256File) (if isJust wrongBankPath then wrongBankPath else wrongBPath)
  let stockA = Image 0x40000 loaderABytes [] [] [] 0 Nothing Nothing
      stockB = Image 0xd0000 loaderBBytes [] [] [] 0 Nothing Nothing
  runA <- runFamily runner cacheRoot (takeDirectory resultsPath </> "domain-a") facts DomainA stockA ownedAImage
  runB <- traverse (runFamily runner cacheRoot (takeDirectory resultsPath </> "domain-b") facts DomainB stockB) ownedBImage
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
          ++ [(name, unlines differences) | run <- runs, (name, Right differences) <- runGuards run, not (null differences)]
          ++ [(name, "control did not reject its mutation") | run <- runs, (name, False) <- runControls run]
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
      controls = map variantRow wrongRuns
      observationControls =
        [ object ["name" .= name, "domain" .= show (runDomain run), "reported" .= passed, "expected" .= ("the mutation is reported different" :: String)]
        | run <- runs, (name, passed) <- runControls run
        ]
      guards =
        [ object ["name" .= name, "domain" .= show (runDomain run), "result" .= outcomeText result, "differences" .= differenceList result]
        | run <- runs, (name, result) <- runGuards run
        ]
      document =
        object
          [ "verdict" .= verdict
          , "cases" .= cases
          , "controls" .= controls
          , "observation_controls" .= observationControls
          , "guards" .= guards
          , "families" .= families
          , "inputs" .= inputs
          , "reuse" .= reuse
          , "failures" .= length failures
          ]
      judgeReport label domain run loaderDigest imageDigest =
        object
          [ "suite" .= ("rtos-fixed-pool-" ++ label)
          , "domain" .= show domain
          , "firmware_sha256" .= loaderDigest
          , "owned_sha256" .= imageDigest
          , "inputs" .= inputs
          , "cases" .= map (caseRow run) (runCases run)
          , "controls" .= [row | (variantDomain, variantRun) <- wrongRuns, variantDomain == domain, row <- [variantRow (variantDomain, variantRun)]]
          , "observation_controls" .= [object ["name" .= name, "domain" .= show (runDomain run), "reported" .= passed] | (name, passed) <- runControls run]
          , "guards" .= [object ["name" .= name, "result" .= outcomeText result, "differences" .= differenceList result] | (name, result) <- runGuards run]
          , "failures" .= length failures
          ]
      reportDirectory = takeDirectory resultsPath
  BL.writeFile (reportDirectory </> "judge-report-a.json") (encode (judgeReport "a" DomainA runA loaderDigestA ownedDigestA))
  forM_ ((,) <$> runB <*> ownedDigestB) $ \(run, digest) ->
    BL.writeFile (reportDirectory </> "judge-report-b.json") (encode (judgeReport "b" DomainB run loaderDigestB digest))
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

origin :: Domain -> M.Map String Word32 -> IO Word32
origin domain symbols = do
  let expected = minimum (bodyRegion : map fst (extents domain))
      entrySymbol = "xm1_rtos_fixed_pool_poll_unchecked"
      entryAddress = entries domain PollUnchecked
  case M.lookup entrySymbol symbols of
    Just address | address == entryAddress -> pure ()
    Just address -> failH (show domain ++ " owned entry is at " ++ show address ++ ", not " ++ show entryAddress)
    Nothing -> failH (show domain ++ " owned symbols lack " ++ entrySymbol)
  forM_ (expectedEntries domain) $ \(address, name) ->
    case M.lookup name symbols of
      Just actual | actual == address -> pure ()
      Just actual -> failH (show domain ++ " " ++ name ++ " is at " ++ show actual ++ ", not " ++ show address)
      Nothing -> failH (show domain ++ " owned symbols lack " ++ name)
  forM_ bodySymbols $ \name ->
    case M.lookup name symbols of
      Just address | address >= bodyRegion -> pure ()
      Just address -> failH (show domain ++ " " ++ name ++ " is at " ++ show address ++ ", below the body region")
      Nothing -> failH (show domain ++ " owned symbols lack " ++ name)
  pure expected

bodySymbols :: [String]
bodySymbols =
  [ "xm1_rtos_fixed_pool_create_body"
  , "xm1_rtos_fixed_pool_delete_body"
  , "xm1_rtos_fixed_pool_get_body"
  , "xm1_rtos_fixed_pool_poll_body"
  , "xm1_rtos_fixed_pool_timed_get_body"
  , "xm1_rtos_fixed_pool_release_body"
  , "xm1_rtos_fixed_pool_poll_unchecked_body"
  ]

expectedEntries :: Domain -> [(Word32, String)]
expectedEntries domain =
  [ (entries domain Create, "xm1_rtos_fixed_pool_create")
  , (entries domain Delete, "xm1_rtos_fixed_pool_delete")
  , (entries domain Get, "xm1_rtos_fixed_pool_get")
  , (entries domain Poll, "xm1_rtos_fixed_pool_poll")
  , (entries domain TimedGet, "xm1_rtos_fixed_pool_timed_get")
  , (entries domain Release, "xm1_rtos_fixed_pool_release")
  , (entries domain PollUnchecked, "xm1_rtos_fixed_pool_poll_unchecked")
  ]

parseSymbols :: B.ByteString -> [Agg.AggregateSymbol]
parseSymbols = either error id . Agg.parseAggregateSymbols

readPlacements :: FilePath -> IO [Agg.SectionPlacement]
readPlacements path = either failH pure . Agg.parsePlacements =<< B.readFile path

readCarriers :: FilePath -> IO Agg.CarrierUnion
readCarriers path = either failH pure . Agg.parseCarrierUnion =<< B.readFile path

-- | The fixed bank that bank-bodied entry veneers branch into.
readBank :: String -> String -> IO Agg.BankImage
readBank bodyFlag symbolsFlag = do
  body <- B.readFile =<< required bodyFlag
  symbols <- B.readFile =<< required symbolsFlag
  either failH pure (Agg.parseBankImage symbols body)

ownedImage :: Domain -> B.ByteString -> [Agg.AggregateSymbol] -> Maybe [Agg.SectionPlacement] -> Maybe Agg.CarrierUnion -> Maybe Agg.BankImage -> IO Image
ownedImage domain bytes symbols placements carriers bank
  | Just sections <- placements = do
      unless (not (null sections)) (failH "aggregate placements are empty")
      union <- maybe (failH ("carrier extents are missing for " ++ show domain)) pure carriers
      fixed <- maybe (failH ("the fixed bank is missing for " ++ show domain)) pure bank
      image <- either failH pure (Agg.aggregateImage symbols bytes)
      forM_ sections $ \section -> do
        _ <- either failH pure (Agg.sliceAggregate image (Agg.placementAddress section) (Agg.placementBytes section))
        pure ()
      let declared = case domain of
            DomainA -> Agg.carrierExtentsA union
            DomainB -> Agg.carrierExtentsB union
          extents' = [(lo, hi - lo) | (lo, hi) <- declared]
      pure (Image (Agg.imageBase image) (Agg.imageBytes image) symbols sections extents' (Agg.carrierFill union) (Just fixed) Nothing)
  | any (isAggregate . Agg.symbolName) symbols =
      failH "aggregate fixed-pool qualification requires --placements-a and --placements-b"
  | otherwise = do
      base <- origin domain (M.fromList [(Agg.symbolName symbol, Agg.symbolAddress symbol) | symbol <- symbols])
      pure (Image base bytes [] [] [] 0 Nothing Nothing)
  where
    isAggregate name = take 20 name == "xm1_platform_veneer_"

-- | The staged loader A and its bank body between `__k2_bank_start` and `__k2_bank_end`; with K5's symbols also the
-- five helper entry stubs and their bank body between `__k5_bank_start` and `__k5_bank_end`.
stagedImage :: B.ByteString -> B.ByteString -> [Agg.AggregateSymbol] -> String -> Maybe String -> Maybe String -> IO Image
stagedImage ffboot loader symbols table helperTable lifecycleTable = do
  let base = 0x40000
      slice :: Word32 -> Word32 -> B.ByteString
      slice address size = B.take (fromIntegral size) (B.drop (fromIntegral address) ffboot)
      at name = [address | row <- lines table, [a, _, _, symbol] <- [words row], symbol == name, [(address, "")] <- [readHex a]]
      runs = [(0x48edc, 0x1ae0), (0x4d49c, 0x120), (0x411cc, 0xf0), (0x4b41c, 0x930), (0x4d6c4, 0x154)]
      spans = [(Agg.symbolAddress symbol, Agg.symbolSize symbol) | symbol <- symbols, Agg.symbolSize symbol > 0
        , Agg.symbolAddress symbol < 0xb00000]
  bank <- case (at "__k2_bank_start", at "__k2_bank_end") of
    ([low], [high]) -> pure (Just (Agg.BankImage low (slice low (high - low))))
    _ -> failH "the K2 symbols do not bound one bank body"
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
  pure (Image base (slice base (fromIntegral (B.length loader))) [] [] [] 0 bank (Just (Staged (spans ++ stubs ++ lifecycleSpans) (runs ++ helperRuns) helperBank lifecycleBank)))

optional :: String -> IO (Maybe FilePath)
optional flag = do
  arguments <- getArgs
  case reverse [drop (index + 1) arguments | (index, argument) <- zip [0 :: Int ..] arguments, argument == flag] of
    [] -> pure Nothing
    [] : _ -> failH (flag ++ " needs a value")
    (value : _) : _ -> Just <$> makeAbsolute value

required :: String -> IO FilePath
required flag = optional flag >>= maybe (failH (flag ++ " is required")) pure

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
