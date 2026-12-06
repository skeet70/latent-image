{-# LANGUAGE OverloadedStrings #-}

-- | Stock against both domains of the startup probe or a pair of staged loaders.
module Main (main) where

import Control.Monad (forM, forM_, unless)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Char (isAlphaNum)
import Data.List (stripPrefix)
import Data.Word (Word32)
import Emulation.CachedNativeBatch (defaultNativeCacheRoot)
import Emulation.Sha256 (sha256, sha256File, sha256Hex)
import FujiAF.Host (failH)
import FujiAF.StorageBudget (checkStorageBudget)
import qualified Replacement.FixedImage.Layout as Fixed
import Replacement.RtosKernelInit.BankSuite
import Replacement.RtosOwnFirst.Regions (Domain (..), domainLabel)
import qualified Replacement.RtosTimer.Layout as Timer
import Numeric (readHex)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath (takeDirectory, (</>))

bankOrigin :: Word32
bankOrigin = Fixed.imageBase + Fixed.headerBytes

-- | Extent bases of the carrier pieces, A then B.
carrierBases :: [(String, Word32, Word32)]
carrierBases =
  [ ("start", 0x40430, 0xd0430)
  , ("tick", 0x40b5c, 0xd0b5c)
  , ("core", 0x43a58, 0xd3a0c)
  , ("tasks", 0x43e18, 0xd3dd4)
  , ("autostart", 0x43f9c, 0xd3f58)
  , ("semaphores", 0x47580, 0xd7540)
  , ("event_flags", 0x48044, 0xd8004)
  , ("data_queues", 0x48e38, 0xd8df8)
  , ("mailboxes", 0x4a9bc, 0xda97c)
  , ("fixed_pools", 0x4b38c, 0xdb34c)
  , ("objects", 0x4cea0, 0xdce60)
  ]

mutantAt :: String -> String -> Word32 -> Word32 -> Word32 -> Mutant
mutantAt name scenario offset = Mutant name scenario (bankOrigin + offset)

mutants :: Domain -> [Mutant]
mutants DomainA =
  [ mutantAt "publish" "publish" 0xbfc 0xe3a0_302c 0xe3a0_3030
  , mutantAt "start-primary-release" "start-primary" 0x1d0 0xe3a0_1001 0xe3a0_1002
  , mutantAt "start-peer-started" "start-peer" 0x290 0xe3a0_4001 0xe3a0_4002
  , mutantAt "start-peer-dispatch-argument" "start-peer" 0x2ac 0xe3e0_0009 0xe3e0_0008
  , mutantAt "configure-core" "configure-core" 0x2fc 0xe3a0_2001 0xe3a0_2002
  , mutantAt "owner-contexts" "owner-contexts" 0xb28 0xe280_403c 0xe280_4040
  , mutantAt "initialize-tasks" "initialize-tasks" 0x418 0xe3a0_a001 0xe3a0_a002
  , mutantAt "autostart" "autostart" 0x37c 0xe311_0002 0xe311_0001
  , mutantAt "semaphores" "semaphores" 0x90c 0xe283_3010 0xe283_3014
  , mutantAt "event-flags" "event-flags" 0xa0c 0xe282_2010 0xe282_2014
  , mutantAt "data-queues" "data-queues" 0x998 0xe282_2020 0xe282_2024
  , mutantAt "mailboxes" "mailboxes" 0x870 0xe3a0_0000 0xe3a0_0001
  , mutantAt "fixed-pools" "fixed-pools" 0xa54 0xe3a0_3000 0xe3a0_3001
  , mutantAt "initialize-objects" "initialize-objects" 0x5e0 0xe3a0_e00f 0xe3a0_e00e
  , mutantAt "tick-timer" "tick-timer-primary-0x00000000" 0x588 0xe3a0_0023 0xe3a0_0024
  ]
mutants DomainB =
  [ mutantAt "publish" "publish" 0xbf4 0xe3a0_302c 0xe3a0_3030
  , mutantAt "start-primary-release" "start-primary" 0x1d0 0xe3a0_1001 0xe3a0_1002
  , mutantAt "start-peer-started" "start-peer" 0x290 0xe3a0_4001 0xe3a0_4002
  , mutantAt "start-peer-dispatch-argument" "start-peer" 0x2ac 0xe3e0_0009 0xe3e0_0008
  , mutantAt "configure-core" "configure-core" 0x2fc 0xe3a0_2002 0xe3a0_2003
  , mutantAt "owner-contexts" "owner-contexts" 0xb24 0xe280_403c 0xe280_4040
  , mutantAt "initialize-tasks" "initialize-tasks" 0x41c 0xe3a0_a002 0xe3a0_a003
  , mutantAt "autostart" "autostart" 0x37c 0xe311_0002 0xe311_0001
  , mutantAt "semaphores" "semaphores" 0x90c 0xe283_3010 0xe283_3014
  , mutantAt "event-flags" "event-flags" 0xa0c 0xe282_2010 0xe282_2014
  , mutantAt "data-queues" "data-queues" 0x994 0xe282_2020 0xe282_2024
  , mutantAt "mailboxes" "mailboxes" 0x870 0xe3a0_0000 0xe3a0_0001
  , mutantAt "fixed-pools" "fixed-pools" 0xa44 0xe3a0_3000 0xe3a0_3001
  , mutantAt "initialize-objects" "initialize-objects" 0x5e0 0xe3a0_e00f 0xe3a0_e00e
  , mutantAt "tick-timer" "tick-timer-primary-0x00000000" 0x58c 0xe3a0_0023 0xe3a0_0024
  ]

releaseMutant :: Mutant
releaseMutant = mutantAt "start-primary-dsb" "start-primary" 0x1dc 0xf57f_f04f 0xe320_f000

data TextSymbol = TextSymbol {symbolName :: String, symbolAddress :: Word32, symbolSize :: Word32}

textSymbols :: FilePath -> IO [TextSymbol]
textSymbols path = do
  contents <- readFile path
  pure [TextSymbol name address size
       | line <- lines contents
       , [addressHex, sizeHex, kind, name] <- [words line]
       , kind == "T" || kind == "t"
       , [(address, "")] <- [readHex addressHex]
       , [(size, "")] <- [readHex sizeHex]
       , size > 0
       ]

-- Rust v0 crate disambiguators differ between the bank probe and carrier builds.
symbolIdentity :: String -> String
symbolIdentity name = case stripPrefix "_R" name of
  Nothing -> name
  Just rust -> stripCrate rust
  where
    stripCrate [] = []
    stripCrate ('C' : 's' : rest) =
      case span isAlphaNum rest of
        (_, '_' : suffix) -> stripCrate suffix
        _ -> 'C' : 's' : stripCrate rest
    stripCrate (c : rest) = c : stripCrate rest

relocateMutants :: Image -> [TextSymbol] -> [TextSymbol] -> [Mutant] -> IO [Mutant]
relocateMutants (Image base bytes) probe staged = mapM relocate
  where
    relocate mutant = do
      let site = mutantAddress mutant
          problem text = failH (mutantName mutant ++ ": " ++ text)
          one text matches = case matches of
            [item] -> pure item
            _ -> problem text
      old <- one "expected one containing probe function"
        [symbol | symbol <- probe, let at = symbolAddress symbol, site >= at, site - at < symbolSize symbol]
      new <- one "expected one corresponding staged function"
        [symbol | symbol <- staged, symbolIdentity (symbolName symbol) == symbolIdentity (symbolName old)]
      let start = symbolAddress new
          size = symbolSize new
      unless (start >= base && size >= 4 && toInteger start + toInteger size <= toInteger base + toInteger (B.length bytes))
        (problem "staged function exceeds its loader")
      at <- one "expected one corresponding instruction in the staged function"
        [p | p <- [start, start + 4 .. start + size - 4], readWordAt bytes (fromIntegral (p - base)) == mutantExpected mutant]
      pure mutant {mutantAddress = at}

main :: IO ()
main = do
  runner <- required "--runner" >>= makeAbsolute
  cacheRoot <- maybe defaultNativeCacheRoot id <$> optional "--cache-root"
  resultsPath <- required "--results"
  batchRoot <- do
    work <- lookupEnv "XM1_RUN_WORK"
    pure $ case work of
      Just directory | not (null directory) -> directory </> "kernel-bank"
      _ -> takeDirectory resultsPath </> "batches"
  loaderA <- required "--loader-a"
  loaderB <- required "--loader-b"
  digestA <- sha256File loaderA
  digestB <- sha256File loaderB
  unless (sha256Hex digestA == "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882") (failH (loaderA ++ " is not the pinned X-M1 1.50 loader"))
  unless (sha256Hex digestB == "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec") (failH (loaderB ++ " is not the pinned X-M1 1.50 loader"))
  stockA <- Image 0x40000 <$> B.readFile loaderA
  stockB <- Image 0xd0000 <$> B.readFile loaderB
  (ownedA, releaseA, mutantsA) <- ownedFor DomainA stockA
  (ownedB, releaseB, mutantsB) <- ownedFor DomainB stockB
  checkStorageBudget (takeDirectory resultsPath)
  createDirectoryIfMissing True cacheRoot
  createDirectoryIfMissing True batchRoot
  createDirectoryIfMissing True (takeDirectory resultsPath)
  runA <- runBankSuite runner cacheRoot batchRoot DomainA stockA ownedA releaseA mutantsA
  runB <- runBankSuite runner cacheRoot batchRoot DomainB stockB ownedB releaseB mutantsB
  let runs = [runA, runB]
      failures =
        [(domainLabel (suiteDomain run), name, outcomeText result) | run <- runs, (name, result) <- suiteCases run, result /= Right []]
          ++ [(domainLabel (suiteDomain run), "mutant " ++ name, message) | run <- runs, (name, Left message) <- suiteMutants run]
          ++ [(domainLabel (suiteDomain run), "release order " ++ role, unwords differences) | run <- runs, (role, differences) <- suiteReleaseOrder run, not (null differences)]
          ++ [(domainLabel (suiteDomain run), "release order mutant " ++ name, message) | run <- runs, (name, Left message) <- suiteReleaseMutants run]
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
                , "owned_a_sha256" .= sha256Hex (sha256 (imageBytes (ownedImage ownedA)))
                , "owned_b_sha256" .= sha256Hex (sha256 (imageBytes (ownedImage ownedB)))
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
          , "release_order" .=
              [ object ["domain" .= domainLabel (suiteDomain run), "role" .= role, "differences" .= differences]
              | run <- runs
              , (role, differences) <- suiteReleaseOrder run
              ]
          , "release_order_mutants" .=
              [ object ["domain" .= domainLabel (suiteDomain run), "mutant" .= name, "detected" .= either (const False) (const True) result, "differences" .= either pure id result]
              | run <- runs
              , (name, result) <- suiteReleaseMutants run
              ]
          , "reuse" .=
              [ object ["domain" .= domainLabel (suiteDomain run), "stock" .= show stock, "owned" .= show owned, "mutants" .= show mutated]
              | run <- runs
              , let (stock, owned, mutated) = suiteReuse run
              ]
          ]
  BL.writeFile resultsPath (encode document)
  forM_ failures $ \(domain, name, message) -> putStrLn (domain ++ " " ++ name ++ ": " ++ message)
  putStrLn (show (sum [length (suiteCases run) | run <- runs]) ++ " comparisons, " ++ show (sum [length (suiteMutants run) | run <- runs]) ++ " mutants, " ++ show (sum [length (suiteReleaseOrder run) | run <- runs]) ++ " release order cases, " ++ show (sum [length (suiteReleaseMutants run) | run <- runs]) ++ " release order mutants, " ++ show (length failures) ++ " failures")
  unless (null failures) exitFailure
  where
    outcomeText (Left message) = "failed: " ++ message
    outcomeText (Right []) = "ok"
    outcomeText (Right differences) = "failed: " ++ unwords differences
    ownedFor domain stock = do
      let label = domainLabel domain
      stagedPath <- optional ("--staged-" ++ label)
      case stagedPath of
        Nothing -> do
          pieces <- forM carrierBases $ \(name, a, b) ->
            Image (if domain == DomainA then a else b) <$> (required ("--carrier-" ++ label ++ "-" ++ name) >>= B.readFile)
          bank <- Image bankOrigin <$> (required ("--bank-" ++ label) >>= B.readFile)
          pure (BankProbe pieces bank, releaseMutant, mutants domain)
        Just path -> do
          staged <- Image (imageBase stock) <$> B.readFile path
          unless (B.length (imageBytes staged) == B.length (imageBytes stock)) (failH "staged loader length differs from stock")
          symbols <- required ("--staged-" ++ label ++ "-symbols") >>= textSymbols
          probe <- required ("--probe-" ++ label ++ "-symbols") >>= textSymbols
          facts <- required "--timer-layout" >>= B.readFile >>= either failH pure . Timer.parseFacts
          updated <- relocateMutants staged probe symbols (releaseMutant : mutants domain)
          case updated of
            barrier : behavior -> pure (StagedLoader staged [(symbolName x, symbolAddress x) | x <- symbols] facts, barrier, behavior)
            [] -> failH "staged release order mutation is missing"

required :: String -> IO FilePath
required flag = optional flag >>= maybe (failH (flag ++ " is required")) pure

-- | The last occurrence wins, so a command line overrides Bazel defaults.
optional :: String -> IO (Maybe FilePath)
optional flag = do
  arguments <- getArgs
  pure $ case [value | (name, value) <- zip arguments (drop 1 arguments), name == flag] of
    [] -> Nothing
    values -> Just (last values)
