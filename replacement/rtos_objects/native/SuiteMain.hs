{-# LANGUAGE OverloadedStrings #-}

-- | Runs the F2 family cases in both entry domains against the stock loaders and the owned
-- stage bins, through the cached native batch, and writes a terminal JSON.
module Main (main) where

import Control.Monad (forM, forM_, unless)
import Data.Aeson (object, (.=), encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (intercalate, isPrefixOf, sort)
import Data.Word (Word32)
import Emulation.CachedNativeBatch (defaultNativeCacheRoot)
import Emulation.Sha256 (sha256File, sha256Hex)
import FujiAF.Host (failH)
import FujiAF.StorageBudget (checkStorageBudget)
import FujiModNativePaths (fujimodNativeCase)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import Numeric (readHex, showHex)
import System.Environment (getArgs, getExecutablePath)
import System.Exit (exitFailure)
import System.FilePath ((</>), takeDirectory)
import Replacement.RtosObjects.Layout (parseFacts)
import Replacement.RtosObjects.Suite (AggregatePayload (..), FamilyRun (..), Image (..), Payload (..), StagedPayload (..), extents, retainedStock, runFamily)
import Replacement.RtosOwnFirst.Regions (Domain (..), GuestAddress (..), Extent (..), hexText)
import qualified Replacement.RtosPlatform.Aggregate as Agg
import qualified Replacement.RtosPlatform.Union as Union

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
  aggregate <- aggregateInputs arguments
  wrong <- wrongInputs arguments
  wrongDigests <- case wrong of
    Nothing -> pure Nothing
    Just _ -> do
      bankPath <- optional "--wrong-bank-body"
      a <- sha256Hex <$> (sha256File =<< maybe (required "--wrong-a-bin") pure bankPath)
      b <- sha256Hex <$> (sha256File =<< maybe (required "--wrong-b-bin") pure bankPath)
      pure (Just (a, b))
  resultsPath <- required "--results"
  facts <- either fail pure . parseFacts =<< B.readFile layoutPath
  loaderABytes <- B.readFile loaderA
  loaderBBytes <- B.readFile loaderB
  -- K4: the owned role boots the staged FFBOOT's loader A with its bank body, named by the K4 link symbols.
  -- Loader B is stock in K4 and is not run.
  -- K5: `--staged-helper-symbols` adds the wait helpers' entry stubs and bank body named by the K5 link symbols.
  -- Each `--mutant NAME:FFBOOT:K5_SYMBOLS:CASE,...` boots a K5 fault variant that must differ on the named cases.
  -- K7a: `--staged-task-symbols` adds the count routines named by the K7a link symbols to the owned role's code; the
  -- in-place S3a, S3b and S3c bodies sit in the stock extents the suite already runs.
  stagedFfboot <- optional "--staged-ffboot"
  stagedSymbols <- optional "--staged-symbols"
  helperSymbols <- optional "--staged-helper-symbols"
  helperTable <- traverse readFile helperSymbols
  taskTable <- traverse readFile =<< optional "--staged-task-symbols"
  -- K7b: `--staged-lifecycle-symbols` adds K7b's entry veneers and bank body.
  lifecycleTable <- traverse readFile =<< optional "--staged-lifecycle-symbols"
  stagedA <- case (stagedFfboot, stagedSymbols) of
    (Just ffboot, Just symbols) -> do
      bytes <- B.readFile ffboot
      payload <- stagedPayload bytes <$> readFile symbols <*> pure helperTable
      pure (Just (fmap (withTaskSpans taskTable) payload >>= withLifecycle bytes lifecycleTable))
    (Just _, Nothing) -> failH "--staged-ffboot needs --staged-symbols"
    _ -> pure Nothing
  mutants <- forM (repeated "--mutant" arguments) $ \spec -> case splitOn ':' spec of
    [name, ffboot, symbols, expected] -> do
      k4 <- maybe (failH "--mutant needs --staged-symbols") readFile stagedSymbols
      payload <- either failH pure =<< (stagedPayload <$> B.readFile ffboot <*> pure k4 <*> (Just <$> readFile symbols))
      digest <- sha256Hex <$> sha256File ffboot
      pure (name, digest, payload, splitOn ',' expected)
    _ -> failH "--mutant takes NAME:FFBOOT:K5_SYMBOLS:CASE,..." 
  (ownedAImage, ownedBImage) <- case (stagedA, aggregate) of
    (Just staged, _) -> either failH (\payload -> pure (payload, payload)) staged
    (_, Just images) -> pure images
    _ -> do
      ownedA <- required "--owned-a-bin"
      ownedB <- required "--owned-b-bin"
      a <- B.readFile ownedA
      b <- B.readFile ownedB
      pure (Standalone (Image (minimum (map fst (extents DomainA))) a),
            Standalone (Image (minimum (map fst (extents DomainB))) b))
  executableDigest <- sha256Hex <$> (sha256File =<< getExecutablePath)
  runnerDigest <- sha256Hex <$> sha256File runner
  loaderDigestA <- sha256Hex <$> sha256File loaderA
  loaderDigestB <- sha256Hex <$> sha256File loaderB
  (imageDigestA, imageDigestB) <- case (stagedFfboot, aggregate) of
    (Just ffboot, _) -> (\digest -> (digest, digest)) . sha256Hex <$> sha256File ffboot
    (_, Just _) -> do
      a <- required "--aggregate-a-bin"
      b <- required "--aggregate-b-bin"
      (,) <$> (sha256Hex <$> sha256File a) <*> (sha256Hex <$> sha256File b)
    _ -> do
      a <- required "--owned-a-bin"
      b <- required "--owned-b-bin"
      (,) <$> (sha256Hex <$> sha256File a) <*> (sha256Hex <$> sha256File b)
  checkStorageBudget (takeDirectory resultsPath)
  createDirectoryIfMissing True cacheRoot
  let stockA = Image 0x40000 loaderABytes
      stockB = Image 0xd0000 loaderBBytes
  runA <- runFamily runner cacheRoot (takeDirectory resultsPath </> "domain-a") facts DomainA stockA ownedAImage
  runB <- case stagedA of
    Just _ -> pure Nothing
    Nothing -> Just <$> runFamily runner cacheRoot (takeDirectory resultsPath </> "domain-b") facts DomainB stockB ownedBImage
  wrongRuns <- case wrong of
    Nothing -> pure []
    Just (wrongA, wrongB) -> do
      wrongRunA <- runFamily runner cacheRoot (takeDirectory resultsPath </> "wrong-domain-a") facts DomainA stockA wrongA
      wrongRunB <- runFamily runner cacheRoot (takeDirectory resultsPath </> "wrong-domain-b") facts DomainB stockB wrongB
      pure [(DomainA, wrongRunA), (DomainB, wrongRunB)]
  mutantRuns <- forM mutants $ \(name, digest, payload, expected) -> do
    run <- runFamily runner cacheRoot (takeDirectory resultsPath </> ("mutant-" ++ name)) facts DomainA stockA payload
    pure (name, digest, expected, run)
  let runs = runA : maybe [] pure runB
      requiredVariantCases = ["helper-release-queued"]
      variantDiffers (Left _) = True
      variantDiffers (Right differences) = not (null differences)
      variantDiffering run = [name | (name, result) <- familyCases run, variantDiffers result]
      variantDetected run = all (`elem` variantDiffering run) requiredVariantCases
      variantRow (domain, run) =
        object
          [ "name" .= ("wrong-variant-pre-correction-" ++ show domain)
          , "domain" .= show domain
          , "image_sha256" .= fmap (\(a, b) -> if domain == DomainA then a else b) wrongDigests
          , "expected" .= ("the pre-correction release body is reported different: " ++ intercalate ", " requiredVariantCases)
          , "reported" .= variantDetected run
          , "differences" .= variantDiffering run
          , "diagnostic_differences" .= ([] :: [String])
          ]
      variantRows = map variantRow wrongRuns
      observationRow run (name, passed) =
        object
          [ "name" .= (name ++ "-" ++ show (familyDomain run))
          , "domain" .= show (familyDomain run)
          , "expected" .= ("the mutation is reported different" :: String)
          , "reported" .= passed
          , "differences" .= (if passed then [] else ["the mutation was accepted"] :: [String])
          , "diagnostic_differences" .= ([] :: [String])
          ]
      failures =
        [(name, message) | run <- runs, (name, Left message) <- familyCases run]
          ++ [(name, unlines differences) | run <- runs, (name, Right differences) <- familyCases run, not (null differences)]
          ++ [(name, unlines differences) | run <- runs, (name, Right differences) <- familyGuards run, not (null differences)]
          ++ [(name, "control did not reject its mutation") | run <- runs, (name, False) <- familyControls run]
          ++ [(show domain, "the pre-correction wrong variant was not detected")
             | (domain, run) <- wrongRuns, not (variantDetected run)]
          ++ [(name, "the mutant was not detected on " ++ intercalate ", " [c | c <- expected, c `notElem` variantDiffering run])
             | (name, _, expected, run) <- mutantRuns, not (all (`elem` variantDiffering run) expected)]
      mutantRow (name, digest, expected, run) =
        object
          [ "name" .= ("mutant-" ++ name)
          , "domain" .= show DomainA
          , "image_sha256" .= (digest :: String)
          , "expected" .= ("the mutant is reported different: " ++ intercalate ", " expected)
          , "reported" .= all (`elem` variantDiffering run) expected
          , "differences" .= variantDiffering run
          , "diagnostic_differences" .= ([] :: [String])
          ]
      rows run =
        [ object
            [ "id" .= (name ++ "-" ++ show (familyDomain run))
            , "domain" .= show (familyDomain run)
            , "entry" .= hex32 entry
            , "extent" .= extent
            , "stock_instructions_inside" .= inside
            , "stock_instructions" .= lookup name (familyStockInstructions run)
            , "result" .= outcomeText result
            , "differences" .= differenceList result
            , "diagnostic_differences" .= ([] :: [String])
            ]
        | (name, result) <- familyCases run
        , Just (entry, extent, inside) <- [lookup name (familyEvidence run)]
        ]
      differenceList (Left message) = [message]
      differenceList (Right []) = []
      differenceList (Right differences) = differences
      outcomeText (Left message) = "failed: " ++ message
      outcomeText (Right []) = "ok"
      outcomeText (Right differences) = "failed: " ++ unlines differences
      families =
        [ object
            [ "domain" .= show (familyDomain run)
            , "family" .= family
            , "cases" .= length [() | (other, _) <- familyCases run, familyOf other == family]
            ]
        | run <- runs
        , family <- unique (map (familyOf . fst) (familyCases run))
        ]
      reuse =
        [ object ["domain" .= show (familyDomain run), "stock" .= show (fst (familyReuse run)), "owned" .= show (snd (familyReuse run))]
        | run <- runs
        ]
      retained =
        [ object
            [ "domain" .= show domain
            , "address" .= hexText address
            , "bytes" .= size
            , "role" .= ("retained-stock" :: String)
            ]
        | (domain, payload) <- (DomainA, ownedAImage) : [(DomainB, ownedBImage) | Just _ <- [runB]]
        , (address, size) <- retainedStock domain payload
        ]
      inputs =
        object
          [ "loader_a_sha256" .= loaderDigestA
          , "loader_b_sha256" .= loaderDigestB
          , "image_a_sha256" .= imageDigestA
          , "image_b_sha256" .= imageDigestB
          , "runner_sha256" .= runnerDigest
          , "suite_sha256" .= executableDigest
          ]
      controls = variantRows ++ map mutantRow mutantRuns
      observationControls = concatMap (\run -> map (observationRow run) (familyControls run)) runs
      guards =
        [ object
            [ "name" .= (name ++ "-" ++ show (familyDomain run))
            , "domain" .= show (familyDomain run)
            , "result" .= outcomeText result
            , "differences" .= differenceList result
            ]
        | run <- runs
        , (name, result) <- familyGuards run
        ]
      verdict = if null failures then "passed" else "failed" :: String
      document =
        object
          [ "verdict" .= verdict
          , "cases" .= concatMap rows runs
          , "controls" .= controls
          , "observation_controls" .= observationControls
          , "guards" .= guards
          , "families" .= families
          , "inputs" .= inputs
          , "reuse" .= reuse
          , "retained" .= retained
          , "failures" .= length failures
          ]
      judgeReport label domain run loaderDigest imageDigest =
        object
          [ "suite" .= label
          , "domain" .= show domain
          , "firmware_sha256" .= loaderDigest
          , "owned_sha256" .= imageDigest
          , "inputs" .= inputs
          , "cases" .= rows run
          , "controls" .= [row | (variantDomain, variantRun) <- wrongRuns, variantDomain == domain, row <- [variantRow (variantDomain, variantRun)]]
          , "observation_controls" .= map (observationRow run) (familyControls run)
          , "guards" .= [object ["name" .= (name ++ "-" ++ show (familyDomain run)), "result" .= outcomeText result, "differences" .= differenceList result] | (name, result) <- familyGuards run]
          , "failures" .= length failures
          ]
      suiteName :: String -> String
      suiteName domainLabel = case aggregate of
        Just _ -> "rtos-objects-aggregate-" ++ domainLabel
        Nothing -> "rtos-objects-" ++ domainLabel
      reportDirectory = takeDirectory resultsPath
  BL.writeFile (reportDirectory </> "judge-report-a.json") (encode (judgeReport (suiteName "a") DomainA runA loaderDigestA imageDigestA))
  forM_ runB $ \run ->
    BL.writeFile (reportDirectory </> "judge-report-b.json") (encode (judgeReport (suiteName "b") DomainB run loaderDigestB imageDigestB))
  forM_ (zip wrongRuns (maybe [] (\(a, b) -> [a, b]) wrongDigests)) $ \((domain, run), digest) -> do
    let (label, loaderDigest) = if domain == DomainA then ("a", loaderDigestA) else ("b", loaderDigestB)
    BL.writeFile (reportDirectory </> ("wrong-judge-report-" ++ label ++ ".json"))
      (encode (judgeReport (suiteName label) domain run loaderDigest digest))
  BL.writeFile resultsPath (encode document)
  forM_ runs $ \run -> forM_ (familyCases run ++ familyGuards run) $ \(name, result) ->
    putStrLn (show (familyDomain run) ++ " " ++ name ++ ": " ++ outcomeText result)
  forM_ failures $ \(name, message) -> putStrLn (name ++ ": " ++ message)
  unless (null failures) exitFailure

-- | The staged payload with K7b's bank body and code spans.
withLifecycle :: B.ByteString -> Maybe String -> Payload -> Either String Payload
withLifecycle ffboot (Just table) (Staged staged) = do
  (bank, spans) <- lifecycleCode ffboot table
  Right (Staged staged {stagedBanks = stagedBanks staged ++ [bank], stagedVeneers = stagedVeneers staged ++ spans})
withLifecycle _ _ payload = Right payload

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

-- | The staged payload with K7a's count routines as owned code.
withTaskSpans :: Maybe String -> Payload -> Payload
withTaskSpans (Just table) (Staged staged) = Staged staged {stagedVeneers = stagedVeneers staged ++ spans}
  where
    spans = [ (address, size) | row <- lines table, [a, s, _, symbol] <- [words row], symbol `elem` ["xm1_k7a_note", "xm1_k7a_gate"]
            , [(address, "")] <- [readHex a], [(size, "")] <- [readHex s] ] :: [(Word32, Word32)]
withTaskSpans _ payload = payload

-- | The staged loader A's code below its data window at 0x4da80, its entry veneers and its bank body between
-- `__k4_bank_start` and `__k4_bank_end`; with K5's symbols also the five helper entry stubs and the bank body between
-- `__k5_bank_start` and `__k5_bank_end`.
stagedPayload :: B.ByteString -> String -> Maybe String -> Either String Payload
stagedPayload ffboot table helperTable = do
  let base = 0x40000
      slice :: Word32 -> Word32 -> B.ByteString
      slice address size = B.take (fromIntegral size) (B.drop (fromIntegral address) ffboot)
      rows = [(address, size, symbol) | row <- lines table, [a, s, _, symbol] <- [words row]
             , [(address, "")] <- [readHex a], [(size, "")] <- [readHex s]] :: [(Word32, Word32, String)]
      at name = [address | (address, _, symbol) <- rows, symbol == name]
      veneers = [(address, size) | (address, size, _) <- rows, size > 0, address < 0xb00000]
      runs = [(0x480cc, 0xd6c), (0x4d39c, 0x100)]
  bank <- case (at "__k4_bank_start", at "__k4_bank_end") of
    ([low], [high]) -> Right (Agg.BankImage low (slice low (high - low)))
    _ -> Left "the K4 symbols do not bound one bank body"
  unless (length veneers == 8 && all (\(address, size) -> size == 4 && any (\(lo, width) -> address >= lo && address < lo + width) runs) veneers)
    (Left "the K4 symbols do not name eight entry veneers inside the flag runs")
  (helperBanks, stubs, helperRuns) <- case helperTable of
    Nothing -> Right ([], [], [])
    Just text -> do
      let helperRows' = [(address, size, symbol) | row <- lines text, [a, s, _, symbol] <- [words row]
                        , [(address, "")] <- [readHex a], [(size, "")] <- [readHex s]] :: [(Word32, Word32, String)]
          helperAt name = [address | (address, _, symbol) <- helperRows', symbol == name]
          stubs' = [(address, size) | (address, size, _) <- helperRows', size > 0, address < 0xb00000]
          runs' = [(0x444e4, 0x150), (0x44744, 0x27c)]
      helperBank <- case (helperAt "__k5_bank_start", helperAt "__k5_bank_end") of
        ([low], [high]) -> Right (Agg.BankImage low (slice low (high - low)))
        _ -> Left "the K5 symbols do not bound one bank body"
      unless (sort (map fst stubs') == [0x444e4, 0x44568, 0x44744, 0x44800, 0x448e4] && all ((== 16) . snd) stubs')
        (Left "the K5 symbols do not name five 16-byte entry stubs at the helper entries")
      Right ([helperBank], stubs', runs')
  pure (Staged (StagedPayload (Image base (slice base (0x4da80 - base))) (bank : helperBanks) (veneers ++ stubs) (runs ++ helperRuns) (not (null stubs))))

repeated :: String -> [String] -> [String]
repeated flag arguments = [value | (key, value) <- zip arguments (drop 1 arguments), key == flag]

splitOn :: Char -> String -> [String]
splitOn separator text = case break (== separator) text of
  (piece, []) -> [piece]
  (piece, _ : rest) -> piece : splitOn separator rest

hex32 :: Word32 -> String
hex32 value = "0x" ++ replicate (8 - length text) '0' ++ text
  where text = showHex value ""

unique :: Eq a => [a] -> [a]
unique [] = []
unique (first : rest) = first : unique (filter (/= first) rest)

familyOf :: String -> String
familyOf name
  | "set-handler-" `isPrefixOf` name = "set-handler"
  | "set-" `isPrefixOf` name = "set"
  | "clear-" `isPrefixOf` name = "clear"
  | "wait-" `isPrefixOf` name = "wait"
  | "poll-" `isPrefixOf` name = "poll"
  | "timed-wait-" `isPrefixOf` name = "timed-wait"
  | "create-" `isPrefixOf` name = "create"
  | "delete-" `isPrefixOf` name = "delete"
  | "send-" `isPrefixOf` name = "send"
  | "release-" `isPrefixOf` name = "release"
  | "helper-" `isPrefixOf` name = "helper"
  | "mailbox-" `isPrefixOf` name = "mailbox"
  | otherwise = name

required :: String -> IO FilePath
required flag = do
  arguments <- getArgs
  case [value | (key,value) <- zip arguments (drop 1 arguments), key == flag] of
    [] -> failH (flag ++ " is required and needs a value")
    values -> pure (last values)

optional :: String -> IO (Maybe FilePath)
optional flag = do
  arguments <- getArgs
  case [value | (key,value) <- zip arguments (drop 1 arguments), key == flag] of
    [] -> pure Nothing
    values -> pure (Just (last values))

aggregateInputs :: [String] -> IO (Maybe (Payload, Payload))
aggregateInputs = aggregateInputsWith "aggregate"

-- | The same load for the deliberately wrong owned variant, named with its own flags.
wrongInputs :: [String] -> IO (Maybe (Payload, Payload))
wrongInputs arguments
  | not (any (`elem` arguments) wrongFlags) = pure Nothing
  | otherwise = aggregateInputsWith "wrong" arguments
  where
    wrongFlags =
      [ "--wrong-a-bin", "--wrong-a-symbols", "--wrong-a-placements"
      , "--wrong-b-bin", "--wrong-b-symbols", "--wrong-b-placements"
      ]

aggregateInputsWith :: String -> [String] -> IO (Maybe (Payload, Payload))
aggregateInputsWith prefix arguments
  | not (any (`elem` arguments) flags') = pure Nothing
  | otherwise = do
      paths <- mapM required flags'
      bank <- bankInput prefix
      case paths of
        [aBin,aSymbols,aPlacements,bBin,bSymbols,bPlacements,carriersPath] -> do
          union <- either (fail . show) pure . Union.parseUnion =<< B.readFile carriersPath
          a <- load DomainA union bank aBin aSymbols aPlacements
          b <- load DomainB union bank bBin bSymbols bPlacements
          pure (Just (a,b))
        _ -> fail "aggregate input arity differs"
  where
    flags' = flags prefix ++ ["--aggregate-carriers"]
    flags name =
      [ "--" ++ name ++ "-a-bin", "--" ++ name ++ "-a-symbols", "--" ++ name ++ "-a-placements"
      , "--" ++ name ++ "-b-bin", "--" ++ name ++ "-b-symbols", "--" ++ name ++ "-b-placements"
      ]
    load domain union bank bin symbolsPath placementsPath = do
      symbols <- either fail pure . Agg.parseAggregateSymbols =<< B.readFile symbolsPath
      placements <- either fail pure . Agg.parsePlacements =<< B.readFile placementsPath
      image <- either fail pure . Agg.aggregateImage symbols =<< B.readFile bin
      let domainMap = Union.domainMap union domain
          carriers = map Union.carrierExtent (Union.mapCarriers domainMap)
          entries = Union.activeEntries domainMap
          runs = Union.runs domainMap
          withinRun address size = any (\(Extent (GuestAddress lo) (GuestAddress hi)) ->
            lo <= address && toInteger address + toInteger size <= toInteger hi) runs
          isVeneer symbol entry =
            Union.entryAddress entry == GuestAddress (Agg.symbolAddress symbol)
              && Union.entryVeneer entry == Agg.symbolName symbol && Agg.symbolSize symbol == 4
          validate address size =
            either fail (const (pure ())) (Agg.sliceAggregate image address size)
      forM_ carriers $ \(Extent (GuestAddress lo) (GuestAddress hi)) ->
        either fail (const (pure ())) (Agg.sliceAggregate image lo (hi-lo))
      unless (any ((== "xm1_rtos_timer_remove_body") . Agg.symbolName) symbols)
        (fail "aggregate objects cases require the owned timer removal body")
      forM_ symbols $ \symbol -> do
        let address = Agg.symbolAddress symbol
            size = Agg.symbolSize symbol
        unless (withinRun address size || any (isVeneer symbol) entries)
          (fail ("aggregate symbol outside admitted placement run or veneer: " ++ show (address,size)))
        validate address size
      forM_ [placement | placement <- placements, Agg.placementBytes placement > 0] $ \placement -> do
        let address = Agg.placementAddress placement
            size = Agg.placementBytes placement
        unless (withinRun address size) (fail ("aggregate placement outside admitted run: " ++ show (address,size)))
        validate address size
      forM_ entries $ \entry ->
        unless (any (`isVeneer` entry) symbols)
          (fail ("aggregate entry missing live veneer: " ++ Union.entryName entry))
      let bankStart = Agg.bankBase bank
          inBank target = bankStart <= target && toInteger target < toInteger bankStart + toInteger (B.length (Agg.bankBytes bank))
      forM_ [entry | entry <- entries, Union.entryBody entry == Agg.BankBody] $ \entry ->
        case Union.resolveEntryTarget image symbols placements entry of
          Right (Union.BankTarget (GuestAddress target)) | inBank target -> pure ()
          _ -> fail ("aggregate entry veneer does not branch into the bank: " ++ Union.entryName entry)
      pure (Aggregate (AggregatePayload image symbols placements carriers (Union.unionFill union) bank))

-- | The fixed bank that bank-bodied entry veneers branch into.
bankInput :: String -> IO Agg.BankImage
bankInput prefix = do
  control <- mapM optional (if prefix == "wrong" then ["--wrong-bank-body", "--wrong-bank-symbols"] else [])
  (bodyPath, symbolPath) <- case control of
    [Just body, Just symbols] -> pure (body, symbols)
    _ | all (== Nothing) control -> (,) <$> required "--bank-body" <*> required "--bank-symbols"
      | otherwise -> failH "the wrong bank requires both --wrong-bank-body and --wrong-bank-symbols"
  body <- B.readFile bodyPath
  symbols <- B.readFile symbolPath
  either fail pure (Agg.parseBankImage symbols body)
