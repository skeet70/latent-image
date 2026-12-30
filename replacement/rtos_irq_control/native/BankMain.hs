{-# LANGUAGE OverloadedStrings #-}

-- | Stock against the fixed-bank IRQ, mask and cache bodies in both domains, with mutants.
-- Takes --runner, --loader-{a,b}, --carrier-{a,b}-{slots,mask-cache,controller,define},
-- --bank-{a,b}, --results and an optional --cache-root. --in-place-{a,b} FFBOOT with --in-place-{a,b}-symbols runs only
-- the named domains, over the composed image's loaders.
module Main (main) where

import Control.Monad (filterM, forM, forM_, unless)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Word (Word32)
import Emulation.CachedNativeBatch (defaultNativeCacheRoot)
import Emulation.OwnedCase (readWordAt)
import Emulation.Sha256 (sha256, sha256File, sha256Hex)
import FujiAF.Host (failH)
import FujiAF.StorageBudget (checkStorageBudget)
import qualified Replacement.FixedImage.Layout as Fixed
import Replacement.RtosIrqControl.BankSuite
import qualified Replacement.RtosOwnFirst.Regions as Regions
import qualified Replacement.RtosPlatform.Aggregate as Platform
import qualified Replacement.RtosPlatform.Union as Union
import Replacement.RtosOwnFirst.Regions (Domain (..), domainLabel)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath (takeDirectory, (</>))

bankOrigin :: Word32
bankOrigin = Fixed.imageBase + Fixed.headerBytes

-- | Extent bases of the carrier pieces, A then B.
carrierBases :: [(String, Word32, Word32)]
carrierBases =
  [ ("slots", 0x41108, 0xd1108)
  , ("mask-cache", 0x42560, 0xd2560)
  , ("controller", 0x42854, 0xd2854)
  , ("define", 0x4d8fc, 0xdd8c0)
  ]

-- | Offsets into each domain's bank body: device store value and order, CP15 operation, missing
-- CP15 operation, missing barrier, mask restore, TPIDRURW write and core identity.
mutants :: Domain -> [Mutant]
mutants domain =
  [ Mutant "raise-bit" "raise-0-5" (at 0xb04 0xafc) 0xe3a0_3001 0xe3a0_3002
  , Mutant "clear-order-first" "clear-0-5" (at 0x2d4 0x2d4) 0xe582_10a0 0xe582_10e0
  , Mutant "clear-order-second" "clear-0-5" (at 0x2d8 0x2d8) 0xe582_10e0 0xe582_10a0
  , Mutant "clean-line-op" "dcache-clean-aligned" (at 0xa4 0xa4) 0xee07_0f3a 0xee07_0f3e
  , Mutant "clean-set-way-op" "dcache-clean-whole-four-way" (at 0x74 0x74) 0xee07_6f5a 0xee07_6f5e
  , Mutant "icache-enable-invalidate" "enable-icache-off" (at 0x1fc 0x1fc) 0xee0f_1f15 0xe320_f000
  , Mutant "dcache-disable-isb" "disable-dcache-on" (at 0x18c 0x18c) 0xf57f_f06f 0xe320_f000
  , Mutant "restore-irq-unmask" "restore-irq-clear-masked" (at 0xebc 0xeb4) 0xf108_0080 0xf10c_0080
  , Mutant "leave-tpidrurw" "leave-outer-primary" (at 0xabc 0xab8) leaveWord 0xe320_f000
  , Mutant "core-index-identity" "core-index-primary" (at 0x428 0x428) 0xe304_0003 0xe304_0004
  ]
  where
    at a b = bankOrigin + if domain == DomainA then a else b
    leaveWord = if domain == DomainA then 0xee0d_2f50 else 0xee0d_3f50

-- | A word unique in one in-place body, its replacement and the case that must fail.
data InPlaceMutant = InPlaceMutant String String String Word32 Word32

inPlaceMutants :: [InPlaceMutant]
inPlaceMutants =
  [ InPlaceMutant "raise-bit" "irq_raise" "raise-0-5" 0xe3a0_3001 0xe3a0_3002
  , InPlaceMutant "clear-order-first" "irq_clear" "clear-0-5" 0xe582_10a0 0xe582_10e0
  , InPlaceMutant "clear-order-second" "irq_clear" "clear-0-5" 0xe582_10e0 0xe582_10a0
  , InPlaceMutant "clean-line-op" "cache_clean_data_range" "dcache-clean-aligned" 0xee07_0f3a 0xee07_0f3e
  , InPlaceMutant "clean-set-way-op" "cache_clean_data_range" "dcache-clean-whole-four-way" 0xee07_6f5a 0xee07_6f5e
  , InPlaceMutant "icache-enable-invalidate" "cache_enable_instruction" "enable-icache-off" 0xee0f_1f15 0xe320_f000
  , InPlaceMutant "dcache-disable-isb" "cache_disable_data" "disable-dcache-on" 0xf57f_f06f 0xe320_f000
  , InPlaceMutant "restore-irq-unmask" "mask_restore_irq_fiq" "restore-irq-fiq-i-open" 0xf10c_0080 0xf108_0080
  , InPlaceMutant "enable-config-store" "irq_enable" "enable-flag-zero-primary" 0xe582_4060 0xe582_4064
  , InPlaceMutant "configure-priority-limit" "irq_configure" "configure-priority-16" 0x9353_000f 0x9353_0010
  , InPlaceMutant "disable-clear" "irq_disable" "disable-line-5-primary" 0xe583_20e0 0xe583_20c0
  , InPlaceMutant "clear-pending-lost" "irq_clear_pending" "clear-pending-primary-5" 0xe780_2101 0xe320_f000
  , InPlaceMutant "define-refusal" "irq_define" "define-zero-handler" 0x13e0_0010 0x13e0_0011
  , InPlaceMutant "slot-enable-refusal" "irq_slot_enable" "slot-enable-line-128" 0x13e0_0004 0x13e0_0005
  , InPlaceMutant "leave-tpidrurw" "irq_leave" "leave-outer-primary" 0xee0d_4f50 0xe320_f000
  , InPlaceMutant "leave-end" "irq_leave" "leave-outer-primary" 0xe580_2200 0xe320_f000
  , InPlaceMutant "enter-uncounted" "irq_enter" "enter-line-37-primary" 0xe58c_3000 0xe320_f000
  , InPlaceMutant "raise-lost" "irq_raise" "raise-0-5" 0xe782_3001 0xe320_f000
  , InPlaceMutant "disable-left-enabled" "irq_disable" "disable-line-5-primary" 0xe583_20a0 0xe320_f000
  , InPlaceMutant "define-priority-15" "irq_define" "define-handler" 0xe591_3008 0xe3a0_300f
  , InPlaceMutant "enter-refusal-uncounted" "irq_enter" "enter-marker-vector-primary" 0xe580_1000 0xe320_f000
  , InPlaceMutant "enter-last-group" "irq_enter" "enter-no-active-primary" 0xe372_009f 0xe372_007f
  , InPlaceMutant "enter-nested-active" "irq_enter" "enter-nested-120-primary" 0x2184_1001 0xe320_f000
  ]

locate :: Domain -> Image -> [Platform.AggregateSymbol] -> InPlaceMutant -> IO Mutant
locate domain (Image start bytes) symbols (InPlaceMutant name body subject expected replacement) = do
  symbol <- findSymbol ("xm1_rtos_" ++ body ++ (if domain == DomainA then "_a" else "_b")) symbols
  let at = Platform.symbolAddress symbol
  case [address | address <- [at, at + 4 .. at + Platform.symbolSize symbol - 4], readWordAt bytes (fromIntegral (address - start)) == expected] of
    [address] -> pure (Mutant name subject address expected replacement)
    sites -> failH (name ++ ": " ++ show (length sites) ++ " sites in " ++ body)

-- | Loader A extents of the seven entries KD5 owns, which must hold stock's bytes: save and restore I, the mask tails,
-- identity, the empty handler, core index with initialize and configure, enable.
stockExtents :: [(Word32, Word32)]
stockExtents = [(0x42574, 0x42588), (0x4259c, 0x425c8), (0x427b8, 0x427d4), (0x42840, 0x42a98), (0x42b00, 0x42eb0)]

readSymbols :: FilePath -> IO [Platform.AggregateSymbol]
readSymbols path = B.readFile path >>= either failH pure . Platform.parseAggregateSymbols

findSymbol :: String -> [Platform.AggregateSymbol] -> IO Platform.AggregateSymbol
findSymbol name symbols = case filter ((== name) . Platform.symbolName) symbols of
  [symbol] -> pure symbol
  _ -> failH ("expected one staged symbol named " ++ name)

relocateMutant :: [Platform.AggregateSymbol] -> [Platform.AggregateSymbol] -> Mutant -> IO Mutant
relocateMutant probe staged mutant =
  case [symbol | symbol <- probe, let start = Platform.symbolAddress symbol, at >= start, at - start < Platform.symbolSize symbol] of
    [source] -> do
      target <- findSymbol (Platform.symbolName source) staged
      let offset = at - Platform.symbolAddress source
      unless (offset + 4 <= Platform.symbolSize target) (failH (mutantName mutant ++ ": mutation is outside the linked body"))
      pure mutant {mutantAddress = Platform.symbolAddress target + offset}
    _ -> failH (mutantName mutant ++ ": expected one source function at the probe site")
  where at = mutantAddress mutant

main :: IO ()
main = do
  runner <- required "--runner" >>= makeAbsolute
  cacheRoot <- maybe defaultNativeCacheRoot id <$> optional "--cache-root"
  resultsPath <- required "--results"
  batchRoot <- do
    work <- lookupEnv "XM1_RUN_WORK"
    pure $ case work of
      Just directory | not (null directory) -> directory </> "irq-bank"
      _ -> takeDirectory resultsPath </> "batches"
  loaderA <- required "--loader-a"
  loaderB <- required "--loader-b"
  digestA <- sha256File loaderA
  digestB <- sha256File loaderB
  unless (sha256Hex digestA == "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882") (failH (loaderA ++ " is not the pinned X-M1 1.50 loader"))
  unless (sha256Hex digestB == "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec") (failH (loaderB ++ " is not the pinned X-M1 1.50 loader"))
  stockA <- Image 0x40000 <$> B.readFile loaderA
  stockB <- Image 0xd0000 <$> B.readFile loaderB
  inPlace <- filterM (fmap (maybe False (const True)) . optional . ("--in-place-" ++) . domainLabel) [DomainA, DomainB]
  let selected = if null inPlace then [DomainA, DomainB] else inPlace
  checkStorageBudget (takeDirectory resultsPath)
  createDirectoryIfMissing True cacheRoot
  createDirectoryIfMissing True batchRoot
  createDirectoryIfMissing True (takeDirectory resultsPath)
  suites <- forM selected $ \domain -> do
    let stock = if domain == DomainA then stockA else stockB
    (owned, controls) <- ownedFor domain stock
    run <- runBankSuite runner cacheRoot batchRoot domain stock owned controls
    pure (run, (domainLabel domain, sha256Hex (sha256 (imageBytes (ownedImage owned)))))
  let runs = map fst suites
      failures =
        [(domainLabel (suiteDomain run), name, outcomeText result) | run <- runs, (name, result) <- suiteCases run, result /= Right []]
          ++ [(domainLabel (suiteDomain run), "mutant " ++ name, message) | run <- runs, (name, Left message) <- suiteMutants run]
      document =
        object
          [ "schema" .= (1 :: Int)
          , "comparisons" .= sum [length (suiteCases run) | run <- runs]
          , "mutants" .= sum [length (suiteMutants run) | run <- runs]
          , "failures" .= length failures
          , "inputs" .=
              object
                [ "loader_a_sha256" .= sha256Hex digestA
                , "loader_b_sha256" .= sha256Hex digestB
                , "owned_sha256" .= [object ["domain" .= label, "sha256" .= digest] | (_, (label, digest)) <- suites]
                ]
          , "cases" .=
              [ object ["domain" .= domainLabel (suiteDomain run), "case" .= name, "result" .= outcomeText result]
              | run <- runs
              , (name, result) <- suiteCases run
              ]
          , "mutant_results" .=
              [ object ["domain" .= domainLabel (suiteDomain run), "mutant" .= name, "detected" .= either (const False) (const True) result, "differences" .= either pure id result]
              | run <- runs
              , (name, result) <- suiteMutants run
              ]
          , "reuse" .=
              [ object ["domain" .= domainLabel (suiteDomain run), "stock" .= show stock, "owned" .= show owned, "mutants" .= show mutated]
              | run <- runs
              , let (stock, owned, mutated) = suiteReuse run
              ]
          ]
  BL.writeFile resultsPath (encode document)
  forM_ failures $ \(domain, name, message) -> putStrLn (domain ++ " " ++ name ++ ": " ++ message)
  putStrLn (show (sum [length (suiteCases run) | run <- runs]) ++ " comparisons, " ++ show (sum [length (suiteMutants run) | run <- runs]) ++ " mutants, " ++ show (length failures) ++ " failures")
  unless (null failures) exitFailure
  where
    outcomeText (Left message) = "failed: " ++ message
    outcomeText (Right []) = "ok"
    outcomeText (Right differences) = "failed: " ++ unwords differences
    ownedFor domain stock = do
      let label = domainLabel domain
      stagedPath <- optional ("--staged-" ++ label)
      inPlacePath <- optional ("--in-place-" ++ label)
      case stagedPath of
        _ | Just path <- inPlacePath -> do
          -- An FFBOOT, whose loaders lie at their load addresses.
          loader <- Image (imageBase stock) . B.take (B.length (imageBytes stock)) . B.drop (fromIntegral (imageBase stock)) <$> B.readFile path
          let shift = imageBase stock - 0x40000
              extent (Image start bytes) (low, high) = B.take (fromIntegral (high - low)) (B.drop (fromIntegral (low + shift - start)) bytes)
          unless (all (\span' -> extent loader span' == extent stock span') stockExtents) (failH "an entry declared stock differs from stock")
          symbols <- required ("--in-place-" ++ label ++ "-symbols") >>= readSymbols
          controls <- mapM (locate domain loader symbols) inPlaceMutants
          enable <- findSymbol ("xm1_rtos_irq_enable_" ++ label) symbols
          configure <- findSymbol ("xm1_rtos_irq_configure_" ++ label) symbols
          pure (InPlace loader [(0x42b00 + shift, Platform.symbolAddress enable), (0x429ac + shift, Platform.symbolAddress configure)], controls)
        Nothing -> do
          pieces <- mapM (\(name, a, b) -> Image (if domain == DomainA then a else b) <$> (required ("--carrier-" ++ label ++ "-" ++ name) >>= B.readFile)) carrierBases
          bank <- Image bankOrigin <$> (required ("--bank-" ++ label) >>= B.readFile)
          pure (BankProbe pieces bank, mutants domain)
        Just path -> do
          staged <- Image (imageBase stock) <$> B.readFile path
          unless (B.length (imageBytes staged) == B.length (imageBytes stock)) (failH "staged loader length differs from stock")
          symbols <- required ("--staged-" ++ label ++ "-symbols") >>= readSymbols
          probe <- required ("--probe-" ++ label ++ "-symbols") >>= readSymbols
          union <- required "--carriers" >>= B.readFile >>= either (failH . show) pure . Union.parseUnion
          let carriers = Union.domainMap union domain
              irqEntries = filter ((== Union.IrqCache) . Union.entryGroup) (Union.mapEntries carriers)
          entries <- mapM (\entry -> do
            let Regions.GuestAddress stockAt = Union.entryAddress entry
                name = if entry `elem` Union.activeEntries carriers then Union.entryVeneer entry else Union.entrySymbol entry
            target <- findSymbol name symbols
            pure (stockAt, Platform.symbolAddress target)) irqEntries
          relocated <- mapM (relocateMutant probe symbols) (mutants domain)
          pure (StagedLoader staged entries, relocated)

required :: String -> IO FilePath
required flag = optional flag >>= maybe (failH (flag ++ " is required")) pure

-- | The last occurrence wins, so a command line overrides Bazel defaults.
optional :: String -> IO (Maybe FilePath)
optional flag = do
  arguments <- getArgs
  pure $ case [value | (name, value) <- zip arguments (drop 1 arguments), name == flag] of
    [] -> Nothing
    values -> Just (last values)
