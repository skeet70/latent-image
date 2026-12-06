{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Monad (forM_)
import Data.Bits ((.&.), (.|.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Bits (complement, xor)
import Data.IORef (modifyIORef', newIORef, readIORef)
import Data.List (isPrefixOf, sort)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word8, Word32)
import Numeric (showHex)
import Fixtures (fixtureDat, patternBytes)
import qualified FujiAF.FirstStage as F
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as Fixed
import Replacement.RtosOwnFirst.Regions (Domain (..), Extent (..), GuestAddress (..), extentEnd, extentStart)
import Replacement.RtosPlatform.Artifact
import Replacement.RtosPlatform.Bank
import Replacement.RtosPlatform.Place
import Replacement.RtosPlatform.Retained
import Replacement.RtosPlatform.Union
import qualified Replacement.RtosPlatform.Aggregate as Aggregate
import System.Environment (getArgs)

synthetic :: Union
synthetic = Union 0xe7f000f0 domainA domainB []
  where
    domain role base body veneer = DomainMap
      { mapDomain = role
      , mapBase = GuestAddress base
      , mapSize = if role == DomainA then 0xdae0 else 0xdaa0
      , mapEntries = [entry (base + 0x430) body veneer]
      , mapCarriers = [Carrier FixedPool (Extent (GuestAddress (base + 0x430)) (GuestAddress (base + 0x530)))]
      , mapExternals = []
      , mapDemand = [Demand FixedPool body 0x20]
      , mapStockWords = []
      , mapPrunedEntries = []
      , mapRootStock = []
      }
    domainA = domain DomainA 0x40000 "body_a" "veneer_a"
    domainB = domain DomainB 0xd0000 "body_b" "veneer_b"
    entry at symbol veneer = Entry FixedPool "test" (GuestAddress at) symbol (".text." ++ symbol) veneer False Aggregate.LoaderBody

linkedFor :: Union -> Linked
linkedFor _ = Linked (bin (GuestAddress 0x40430)) (symbols (GuestAddress 0x40430) "veneer_a" "body_a") "" [(0x40460, 8)] noOwned (bin (GuestAddress 0xd0430)) (symbols (GuestAddress 0xd0430) "veneer_b" "body_b") "" [(0xd0460, 8)] noOwned bankSymbolsText

noOwned :: OwnedLink
noOwned = OwnedLink [] []

-- | The record's first body byte.
bodyStart, familyA, familyB, bodyEnd :: Word32
bodyStart = Fixed.imageBase + Fixed.headerBytes
familyA = bodyStart
familyB = bodyStart + 0x10
bodyEnd = bodyStart + 0x40

symbolRow :: Word32 -> Word32 -> String -> B.ByteString
symbolRow at size name = C.pack (hex at ++ " " ++ hex size ++ " T " ++ name)

-- | A 0x40-byte fixed body holding one family body per domain.
bankSymbolsText :: B.ByteString
bankSymbolsText = C.unlines
  [ symbolRow bodyStart 0 "__fixed_body_start"
  , symbolRow familyA 0x10 "family_a"
  , symbolRow familyB 0x10 "family_b"
  , symbolRow bodyEnd 0 "__fixed_body_end"
  ]

branchWord :: Word32 -> Word32 -> Word32
branchWord source target = 0xea000000 .|. (((target - source - 8) `shiftR` 2) .&. 0xffffff)

-- | The synthetic union with its one entry per domain bodied in the bank.
bankUnion :: Union
bankUnion = synthetic
  { unionA = (unionA synthetic) { mapEntries = [bankEntry 0x40430 "family_a" "veneer_a"], mapDemand = [] }
  , unionB = (unionB synthetic) { mapEntries = [bankEntry 0xd0430 "family_b" "veneer_b"], mapDemand = [] }
  }
  where
    bankEntry at symbol veneer = Entry EventFlag "test" (GuestAddress at) symbol (".text." ++ symbol) veneer False Aggregate.BankBody

-- | Platform links whose only owned bytes are the bank-entry veneers.
bankLinked :: Word32 -> Word32 -> Linked
bankLinked targetA targetB =
  Linked (veneerBin 0x40430 targetA) (veneerSymbol 0x40430 "veneer_a") "" [] noOwned (veneerBin 0xd0430 targetB) (veneerSymbol 0xd0430 "veneer_b") "" [] noOwned bankSymbolsText
  where
    veneerBin at target = U.putWord32 (branchWord at target) <> B.replicate 0xfc 0
    veneerSymbol at veneer = C.pack (hex at ++ " 00000004 T " ++ veneer ++ "\n")

bin :: GuestAddress -> B.ByteString
bin (GuestAddress _base) =
  B.concat
    [ U.putWord32 0xea000002
    , B.replicate 0x0c 0
    , U.putWord32 0xe12fff1e
    , U.putWord32 0
    , B.concat (replicate 6 (U.putWord32 0xe1a00000))
    , B.replicate (0x100 - 0x30) 0
    ]

symbols :: GuestAddress -> String -> String -> B.ByteString
symbols (GuestAddress base) veneer body =
  C.unlines
    [ C.pack (hex base ++ " 00000004 T " ++ veneer)
    , C.pack (hex (base + 0x10) ++ " 00000020 T " ++ body)
    ]

hex :: Word32 -> String
hex value = let digits = showHex value "" in replicate (8 - length digits) '0' ++ digits

sourceFor :: Either StageError CanonicalSource
sourceFor = canonicalSource fixtureDat (fixtureLoader DomainA) (fixtureLoader DomainB)

fixtureLoader :: Domain -> B.ByteString
fixtureLoader domain =
  let (offset, size) = if domain == DomainA then (0x60000, 0xdae0) else (0x70000, 0xdaa0)
  in B.map complement (B.take size (B.drop offset (patternBytes 0x80000)))

withLink :: Union -> Linked -> Either StageError (CanonicalSource, Admitted, Staged)
withLink union linked = do
  source <- sourceFor
  bank <- either (Left . BankRejected) Right (parseBank (linkedBankSymbols linked))
  admitted <- admit union source linked (RetainedImages [] (B.replicate (fromIntegral (bankEnd bank - bankStart bank)) 0) Nothing)
  staged <- stage admitted
  pure (source, admitted, staged)

branchingRuns :: [Extent]
branchingRuns =
  [ Extent (GuestAddress 0x1000) (GuestAddress 0x10c8)
  , Extent (GuestAddress 0x10c8) (GuestAddress 0x1190)
  , Extent (GuestAddress 0x1190) (GuestAddress 0x1258)
  ]
    ++ [Extent (GuestAddress start) (GuestAddress (start + 0x4c)) | start <- [0x1258, 0x12a4, 0x12f0, 0x133c, 0x1388]]
    ++ [Extent (GuestAddress 0x10000) (GuestAddress 0x10064)]

branchingSections :: [Section]
branchingSections =
  [ Section ".text.s2_save" 40 4
  , Section ".text.s2_resume" 32 4
  , Section ".rodata.s2_pool" 8 4
  , Section ".text.fill_a" 150 4
  , Section ".text.fill_b" 150 4
  , Section ".text.fill_c" 150 4
  ]

main :: IO ()
main = do
  arguments <- getArgs
  failures <- newIORef (0 :: Int)
  let check name ok = if ok then pure () else modifyIORef' failures (+ 1) >> putStrLn ("FAIL " ++ name)
      expectLeft name predicate result = case result of
        Left err -> check name (predicate err)
        Right _ -> check name False
  let literalUser = GuestAddress 0x40420
      startupUnion = synthetic
        { unionA = (unionA synthetic)
            { mapCarriers = [Carrier KernelStartup (Extent (GuestAddress 0x40430) (GuestAddress 0x40530))] }
        }
      retainedRead = U.putWord32 0xe59f001c
      unscoped union = retainedScope union M.empty M.empty
  expectLeft "retained literal read into a replacement carrier refuses admission"
    (\err -> case err of RetainedReference DomainA _ -> True; _ -> False)
    (admitRetained (unscoped startupUnion) startupUnion literalUser retainedRead)
  check "retained literal read outside the replacement carrier passes"
    (admitRetained (unscoped startupUnion) startupUnion literalUser (U.putWord32 0xe51f001c) == Right ())
  let rootUnion = synthetic { unionA = (unionA synthetic) { mapRootStock = [Extent (GuestAddress 0x40000) (GuestAddress 0x40440)] } }
      stockLoader = B.replicate 0x600 0
      pooledLoader = B.concat [B.replicate 0x434 0, U.putWord32 0xe7f000f0, B.replicate 0xc 0, U.putWord32 0xe7f000f0, B.replicate 0x1b8 0]
      rootScope = retainedScope rootUnion (M.fromList [(DomainA, stockLoader), (DomainB, B.empty)]) (M.fromList [(DomainA, pooledLoader), (DomainB, B.empty)])
      retainedWord value = admitRetained rootScope rootUnion (GuestAddress 0x61c400) (U.putWord32 value)
  expectLeft "a retained word reaching a word Root left stock and pooling overwrites refuses admission"
    (\err -> case err of RetainedReference DomainA (Reference _ AddressWord (Extent (GuestAddress 0x40434) _)) -> True; _ -> False)
    (retainedWord 0x40434)
  check "a retained word reaching a word Root wrote passes admission"
    (retainedWord 0x40444 == Right ())
  let protectedUnion = startupUnion { unionA = (unionA startupUnion) { mapStockWords = [GuestAddress 0x40444] } }
  expectLeft "retained word cannot be part of a link region"
    (\err -> case err of StockWordInCarrier DomainA (GuestAddress 0x40444) _ -> True; _ -> False)
    (parseUnion (encodeUnion protectedUnion))
  let adapter = GuestAddress 0x412bc
      publisher = OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe30102bc, 0xe3400004, 0xe5810018]))] []
      prunedUse kind site err = case err of
        OwnedPrunedReference DomainA (Reference (GuestAddress at) found (Extent start _)) -> at == site && found == kind && start == adapter
        _ -> False
  expectLeft "owned code publishing a pruned adapter address refuses admission"
    (prunedUse WideAddress 0x40504) (admitOwnedReferences DomainA [adapter] publisher)
  expectLeft "an adapter derived by ADD from a split MOVW/MOVT refuses admission"
    (\err -> case err of OwnedPrunedReference DomainA (Reference (GuestAddress 0x4050c) WideAddress (Extent (GuestAddress 0x412cc) _)) -> True; _ -> False)
    (admitOwnedReferences DomainA [GuestAddress 0x412cc]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe30122bc, 0xe59f00a0, 0xe3402004, 0xe2823010]))] []))
  expectLeft "an adapter derived by ADD from a callee-saved literal after a call and a barrier refuses admission"
    (prunedUse WideAddress 0x4050c)
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe59f6008, 0xebfffffd, 0xf57ff04f, 0xe2863010, 0x000412ac]))] []))
  expectLeft "a MOVW/MOVT pair split by CPSID I refuses admission"
    (prunedUse WideAddress 0x40508)
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe30122bc, 0xf10c0080, 0xe3402004, 0xe12fff1e]))] []))
  expectLeft "a literal reaching an ADD only through a taken conditional branch refuses admission"
    (prunedUse WideAddress 0x40514)
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32
        [0xe59f6018, 0xe3500000, 0x0a000001, 0xe3a03000, 0xea000000, 0xe2863010, 0xe12fff33, 0xe12fff1e, 0x000412ac]))] []))
  expectLeft "a MOVW/MOVT pair split by MSR refuses admission"
    (prunedUse WideAddress 0x40508)
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe30122bc, 0xe121f000, 0xe3402004, 0xe12fff1e]))] []))
  expectLeft "a MOVW/MOVT pair split by LDREX of another register refuses admission"
    (prunedUse WideAddress 0x40508)
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe30122bc, 0xe1901f9f, 0xe3402004, 0xe12fff1e]))] []))
  check "a call drops an argument register's value"
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe59f3008, 0xebfffffd, 0xe2833010, 0xe12fff1e, 0x000412ac]))] []) == Right ())
  check "a relocated owned address placed over a pruned entry passes"
    (admitOwnedReferences DomainA [adapter] publisher
      { ownedRelocations = [Relocated (GuestAddress site) adapter AddressWord SectionSymbol | site <- [0x40500, 0x40504]] } == Right ())
  expectLeft "an owned literal-pool word holding a pruned entry refuses admission"
    (prunedUse AddressWord 0x40508)
    (admitOwnedReferences DomainA [adapter] (OwnedLink [(GuestAddress 0x40500, B.concat (map U.putWord32 [0xe59f3000, 0xe12fff33, 0x000412bc]))] []))
  expectLeft "a relocation to an absolute symbol at a pruned entry refuses admission"
    (prunedUse DirectBranch 0x40500)
    (admitOwnedReferences DomainA [adapter] (OwnedLink [(GuestAddress 0x40500, U.putWord32 0xeb00036d)] [Relocated (GuestAddress 0x40500) adapter DirectBranch AbsoluteSymbol]))
  let outsideAt = OwnedLink . pure . (,) (GuestAddress 0x411b4) . B.concat . map U.putWord32
  expectLeft "an unrelocated ADD from the PC that leaves its section for a pruned entry refuses admission"
    (prunedUse PcAddress 0x411b4) (admitOwnedReferences DomainA [adapter] (outsideAt [0xe28f0c01, 0xe12fff1e] []))
  expectLeft "an unrelocated PC-relative load of a pruned entry outside its section refuses admission"
    (prunedUse LiteralRead 0x411b4) (admitOwnedReferences DomainA [adapter] (outsideAt [0xe59f0100, 0xe12fff1e] []))
  check "an ADD from the PC to owned code placed over a pruned entry passes"
    (admitOwnedReferences DomainA [adapter]
      (OwnedLink [(GuestAddress 0x412b0, B.concat (map U.putWord32 [0xe28f0004, 0xe12fff1e, 0xe1a00000, 0xe12fff1e]))] []) == Right ())
  let carrierImports = "{\"fill_word\":\"0xe7f000f0\",\"domains\":{\"a\":{\"carriers\":[],\"entries\":[{\"address\":\"0x40430\",\"symbol\":\"kept\"},{\"address\":\"0x40440\",\"symbol\":\"pruned\"}],\"pruned_entries\":[\"0x40440\"]},\"b\":{\"carriers\":[],\"entries\":[]}}}"
  check "fixed-bank imports exclude pruned loader entries"
    (fmap (map Aggregate.carrierEntrySymbol . Aggregate.carrierEntriesA) (Aggregate.parseCarrierUnion carrierImports) == Right ["kept"])
  case arguments of
    [carriersPath, symbolsAPath, symbolsBPath] -> do
      carriersBytes <- B.readFile carriersPath
      case parseUnion carriersBytes of
        Left err -> check ("census carriers parse: " ++ show err) False
        Right union -> forM_ [DomainA, DomainB] $ \domain -> do
          symbolsBytes <- B.readFile (if domain == DomainA then symbolsAPath else symbolsBPath)
          case Aggregate.parseAggregateSymbols symbolsBytes of
            Left err -> check ("census symbols parse: " ++ err) False
            Right linkedSymbols -> do
              let dm = domainMap union domain
                  veneers = map entryVeneer (mapEntries dm)
                  linked = sort [(Aggregate.symbolName symbol, Aggregate.symbolSize symbol) | symbol <- linkedSymbols, Aggregate.symbolName symbol `notElem` veneers]
                  demand = sort [(demandSymbol row, fromIntegral (demandBytes row)) | row <- mapDemand dm]
              check ("census rows equal the linked symbols for " ++ show domain) (linked == demand)
    _ -> check "census test needs the carriers and both symbol files" False
  check "zero-extent labels do not become native functions"
    (Aggregate.parseAggregateSymbols "0004282c 00000000 T label\n00042830 00000004 T function\n"
      == Right [Aggregate.AggregateSymbol "function" 0x42830 4])
  let aliasEntry = Entry S3d "terminate" (GuestAddress 0x1000) "terminate" ".text.scheduler_timeout_entry" "veneer" False Aggregate.LoaderBody
      aliasImage = Aggregate.AggregateImage 0x1000 (U.putWord32 0xea000002 <> B.replicate 0x0c 0 <> U.putWord32 0xea000002 <> B.replicate 0x10 0)
      aliasSymbols = [Aggregate.AggregateSymbol "veneer" 0x1000 4, Aggregate.AggregateSymbol "terminate_body" 0x1020 4]
      aliasPlacement = Aggregate.SectionPlacement 0x1010 4 ".text.scheduler_timeout_entry"
      resolvedAlias = resolveEntryTarget aliasImage aliasSymbols [aliasPlacement] aliasEntry
  check "allocated public thunk resolves without a zero-size function"
    (resolvedAlias == Right (LinkedTarget (Aggregate.AggregateSymbol "terminate" 0x1010 4)))
  expectLeft "entry thunk corruption is refused" (const True)
    (resolveEntryTarget (Aggregate.AggregateImage 0x1000 (B.replicate 0x24 0)) aliasSymbols [aliasPlacement] aliasEntry)
  expectLeft "fixed veneer corruption is refused" (const True)
    (resolveEntryTarget (Aggregate.AggregateImage 0x1000 (U.putWord32 0 <> B.drop 4 (Aggregate.imageBytes aliasImage))) aliasSymbols [aliasPlacement] aliasEntry)
  expectLeft "unallocated zero-size alias is refused" (const True)
    (resolveEntryTarget aliasImage aliasSymbols [] aliasEntry)
  let carrierImage = Aggregate.AggregateImage 0x1000 (B.pack [0 .. 15])
      carrierSymbols = [Aggregate.AggregateSymbol "body" 0x1000 4]
      carrierPlacement = Aggregate.SectionPlacement 0x1008 4 ".text.body"
      carrierFill = 0xe7f000f0
      fillWord = B.pack [0xf0, 0x00, 0xf0, 0xe7]
      composed = Aggregate.carrierBytes carrierFill carrierSymbols [carrierPlacement] carrierImage 0x1000 16
      stockBase = B.replicate 0x20 0xaa
      installed = Aggregate.installCarriers 0x1000 stockBase carrierFill carrierSymbols [carrierPlacement] carrierImage [(0x1004, 8)]
  check "carrier bytes take linked image bytes where a symbol or placement covers them"
    (composed == Right (B.pack [0, 1, 2, 3] <> fillWord <> B.pack [8, 9, 10, 11] <> fillWord))
  check "carrier installation leaves bytes outside the extent at their stock value"
    (installed == Right (B.take 4 stockBase <> fillWord <> B.pack [8, 9, 10, 11] <> B.drop 12 stockBase))
  expectLeft "a carrier outside the linked image is refused" (const True)
    (Aggregate.carrierBytes carrierFill carrierSymbols [carrierPlacement] carrierImage 0x1010 4)
  let zeroSlack = B.pack [0, 1, 2, 3] <> B.replicate 4 0 <> B.pack [8, 9, 10, 11] <> B.replicate 4 0
      artifactSymbols = either error id (F.parseSymbols "00001000 00000004 T body\n")
      artifactStaged = installCarrier DomainA carrierFill artifactSymbols [(0x1008, 4)] zeroSlack (Extent (GuestAddress 0x1000) (GuestAddress 0x1010))
      aggregateStaged = Aggregate.carrierBytes carrierFill carrierSymbols [carrierPlacement] (Aggregate.AggregateImage 0x1000 zeroSlack) 0x1000 16
  check "the artifact and aggregate staged-byte definitions agree"
    ((either (Left . show) Right artifactStaged :: Either String B.ByteString) == either Left Right aggregateStaged)
  expectLeft "the artifact definition refuses nonzero slack that the aggregate definition overwrites" (const True)
    (installCarrier DomainA carrierFill artifactSymbols [(0x1008, 4)] (B.pack [0 .. 15]) (Extent (GuestAddress 0x1000) (GuestAddress 0x1010)))
  check "carrier parser retains emitted entry sections"
    (case parseUnion (encodeUnion synthetic) of
      Right parsed -> map entrySection (mapEntries (unionA parsed)) == [".text.body_a"]
      Left _ -> False)
  expectLeft "entry thunk without a genuine positive-size body is refused" (const True)
    (resolveEntryTarget aliasImage [] [aliasPlacement] aliasEntry)
  forM_ [DomainA, DomainB] $ \domain -> do
    let mutate bytes = B.cons (B.head bytes `xor` 1) (B.tail bytes)
        loader candidate = (if candidate == domain then mutate else id) (fixtureLoader candidate)
    expectLeft ("same-size loader mismatch refuses in domain " ++ show domain)
      (== LoaderMismatch domain)
      (canonicalSource fixtureDat (loader DomainA) (loader DomainB))
    expectLeft ("truncated loader refuses in domain " ++ show domain)
      (== LoaderMismatch domain)
      (canonicalSource fixtureDat
        ((if domain == DomainA then B.tail else id) (fixtureLoader DomainA))
        ((if domain == DomainB then B.tail else id) (fixtureLoader DomainB)))
  case withLink synthetic (linkedFor synthetic) of
    Left err -> check ("positive admission: " ++ show err) False
    Right (source, admitted, staged) -> do
      check "candidate DAT differs" (stagedDat staged /= fixtureDat)
      check "restore yields the fixture" (restore admitted (stagedDat staged) == Right fixtureDat)
      check "confined candidate changes only the carrier" (confineChanges admitted (stagedDat staged) == Right ())
      let rootStockUnion = synthetic { unionA = (unionA synthetic) { mapRootStock = [Extent (GuestAddress 0x40000) (GuestAddress 0x40600)] } }
          imagesWith word = case parseBank bankSymbolsText of
            Right bank -> RetainedImages [(GuestAddress 0x61c400, U.putWord32 word)] (B.replicate (fromIntegral (bankEnd bank - bankStart bank)) 0) Nothing
            Left _ -> RetainedImages [] B.empty Nothing
      expectLeft "a stock image word reaching a word Root left stock and pooling overwrites refuses admission"
        (\err -> case err of RetainedReference DomainA (Reference (GuestAddress 0x61c400) AddressWord _) -> True; _ -> False)
        (admit rootStockUnion source (linkedFor synthetic) (imagesWith 0x40460))
      check "a stock image word outside the retained scope passes admission"
        (either (const False) (const True) (admit rootStockUnion source (linkedFor synthetic) (imagesWith 0x40600)))
      let tableAt = bodyStart + 0x20
          tableSymbols = bankSymbolsText <> symbolRow tableAt 8 "_RNvNtCs1a2b3c_20xm1_property_service14property_table10PROPERTIES" <> C.pack "\n"
          tableLinked = (linkedFor synthetic) { linkedBankSymbols = tableSymbols }
          bodyWith offset = B.replicate offset 0 <> U.putWord32 0x40460 <> B.replicate (0x40 - offset - 4) 0
          bankImages offset relocations = RetainedImages [] (bodyWith offset) relocations
      check "a carrier-valued word inside a declared encoding table passes admission"
        (either (const False) (const True) (admit rootStockUnion source tableLinked (bankImages 0x24 (Just S.empty))))
      expectLeft "the same word in owned bank bytes outside a declared table refuses admission"
        (\err -> case err of RetainedReference DomainA (Reference (GuestAddress at) AddressWord _) -> at == bodyStart + 0x30; _ -> False)
        (admit rootStockUnion source tableLinked (bankImages 0x30 (Just S.empty)))
      expectLeft "a relocated word inside a declared encoding table refuses admission"
        (\err -> case err of EncodingTableRelocation _ (GuestAddress at) -> at == tableAt + 4; _ -> False)
        (admit rootStockUnion source tableLinked (bankImages 0x24 (Just (S.singleton (GuestAddress (tableAt + 4))))))
      expectLeft "a declared encoding table without the bank's relocations refuses admission"
        (\err -> case err of EncodingTableUnchecked _ -> True; _ -> False)
        (admit rootStockUnion source tableLinked (bankImages 0x24 Nothing))
      check "staged loader differs from stock" (stagedLoader staged DomainA /= sourceLoaders source M.! DomainA)
      check "staged loader B differs from stock" (stagedLoader staged DomainB /= sourceLoaders source M.! DomainB)
      case canonicalSource (stagedDat staged) (stagedLoader staged DomainA) (stagedLoader staged DomainB) of
        Left err -> check ("extract staged DAT: " ++ show err) False
        Right extracted -> forM_ [DomainA, DomainB] $ \domain -> do
          let base = if domain == DomainA then 0x40430 else 0xd0430
              loaderBase = if domain == DomainA then 0x40000 else 0xd0000
              body = B.take 0x20 (B.drop 0x10 (bin (GuestAddress base)))
              loader = sourceLoaders extracted M.! domain
          check "allocated body bytes survive DAT staging" (B.take 0x20 (B.drop (fromIntegral (base + 0x10 - loaderBase)) loader) == body)
          check "extracted DAT matches staged loader" (loader == stagedLoader staged domain)
          check "uncovered carrier slack receives trap fill" (B.take 4 (B.drop (fromIntegral (base + 4 - loaderBase)) loader) == U.putWord32 0xe7f000f0)
          check "allocated readonly zero words survive DAT staging" (B.take 8 (B.drop (fromIntegral (base + 0x30 - loaderBase)) loader) == B.replicate 8 0)
  let refusedDemand = synthetic { unionA = (unionA synthetic) { mapDemand = [Demand FixedPool "body_a" 0x100] } }
  expectLeft "demand larger than the largest run refuses" (\e -> case e of FitRejected (CarrierDeficit DomainA FixedPool "body_a" 0x100 0xfc) -> True; _ -> False) (withLink refusedDemand (linkedFor synthetic))
  let movedVeneer = synthetic { unionA = (unionA synthetic) { mapEntries = [Entry FixedPool "test" (GuestAddress 0x40434) "body_a" ".text.body_a" "veneer_a" False Aggregate.LoaderBody] } }
  expectLeft "a moved entry refuses" (\e -> case e of EntryMoved DomainA _ (GuestAddress 0x40430) -> True; _ -> False) (withLink movedVeneer (linkedFor synthetic))
  let wrongSize = synthetic { unionA = (unionA synthetic) { mapDemand = [Demand FixedPool "body_a" 0x24] } }
  expectLeft "a demand-size mismatch refuses" (\e -> case e of DemandSize DomainA _ 0x20 -> True; _ -> False) (withLink wrongSize (linkedFor synthetic))
  let dataLink = (linkedFor synthetic) { linkedSymbolsA = linkedSymbolsA (linkedFor synthetic) <> C.pack "00040500 00000004 D data_a\n" }
  expectLeft "a data symbol refuses" (\e -> case e of DataSymbol DomainA "data_a" -> True; _ -> False) (withLink synthetic dataLink)
  let dirtyLink = (linkedFor synthetic) { linkedBinA = B.take 0xd0 (linkedBinA (linkedFor synthetic)) <> U.putWord32 0x12345678 <> B.drop 0xd4 (linkedBinA (linkedFor synthetic)) }
  expectLeft "a nonzero slack word refuses" (\e -> case e of SlackNotFillOrZero DomainA (GuestAddress 0x40500) -> True; _ -> False) (withLink synthetic dirtyLink)
  let overlapping = synthetic { unionA = (unionA synthetic) { mapCarriers = [Carrier FixedPool (Extent (GuestAddress 0x40430) (GuestAddress 0x40530)), Carrier S1 (Extent (GuestAddress 0x40500) (GuestAddress 0x40600))] } }
  case parseUnionError overlapping of
    Just _ -> pure ()
    Nothing -> check "overlapping carriers are refused by the parser" False
  case withLink synthetic (linkedFor synthetic) of
    Left err -> check ("change-confinement setup: " ++ show err) False
    Right (_, admitted, _) -> do
      let outside = 0x10
          mutated = B.take outside fixtureDat <> B.singleton (B.index fixtureDat outside `xorByte` 0x01) <> B.drop (outside + 1) fixtureDat
      expectLeft "a change outside the union refuses" (\e -> case e of ChangeOutside _ -> True; _ -> False) (confineChanges admitted mutated)
  let tinyRuns = [Extent (GuestAddress 0x1000) (GuestAddress 0x1064)]
      tinySections = [Section ".text.s2_save" 40 4, Section ".text.s2_resume" 32 4, Section ".text.big" 100 4]
  case solveSections 20 tinyRuns tinySections of
    Left (SearchExhausted _) -> pure ()
    Left err -> check ("bounded packing: " ++ show err) False
    Right _ -> check "bounded packing accepted an impossible assignment" False
  -- Three 200-byte runs hold the 150-byte sections; five 76-byte runs hold the
  -- save/resume bundle but not the pool. The first three bundle runs leave two
  -- 200-byte runs for three sections, the fourth leaves all three.
  case solveSections 20 branchingRuns branchingSections of
    Left (SearchExhausted _) -> pure ()
    Left err -> check ("branching budget: " ++ show err) False
    Right _ -> check "branching budget placed under an exhausted cumulative budget" False
  case solveSections 200 branchingRuns branchingSections of
    Left err -> check ("branching budget success: " ++ show err) False
    Right placements ->
      check "branching placement is not publicly admissible" (admitPlacement branchingRuns branchingSections placements == Right ())
  check "runs carry the group of their carrier"
    (groupedRuns (unionA synthetic) == [(FixedPool, Extent (GuestAddress 0x40434) (GuestAddress 0x40530))])
  let reservedRuns = [Extent (GuestAddress 0x2000) (GuestAddress 0x2064), Extent (GuestAddress 0x3000) (GuestAddress 0x30c8)]
      reservedSections = [Section ".text.group_a" 0x40 4, Section ".text.group_b" 0x60 4]
  case placeReserved reservedRuns [] [1] [Section ".text.group_a" 0xd0 4] of
    Left (NoEligibleRun ".text.group_a" 0xd0 _) -> pure ()
    Left err -> check ("reserved deficit: " ++ show err) False
    Right _ -> check "a reserved section that needs another group's run was placed" False
  case placeReserved reservedRuns [] [0, 1] reservedSections of
    Left err -> check ("reserved packing: " ++ show err) False
    Right placements -> do
      check "reserved packing uses only its own runs" (all ((`elem` [0, 1]) . placementRun) placements)
      check "reserved packing takes the tightest run first"
        ([(placementRun p, sectionName (placementSection p)) | p <- placements] == [(0, ".text.group_b"), (1, ".text.group_a")])
  case placeReserved reservedRuns [(".text.group_a", 1)] [0, 1] reservedSections of
    Left err -> check ("reserved pin: " ++ show err) False
    Right placements -> do
      let at name = [(placementRun p, placementOffset p) | p <- placements, sectionName (placementSection p) == name]
      check "a pinned section starts its run" (at ".text.group_a" == [(1, 0)])
      check "the remaining sections fill the leftover run" (at ".text.group_b" == [(0, 0)])
  case placeReserved reservedRuns [(".text.group_a", 2)] [0, 1] reservedSections of
    Left (PinOutsideGroup ".text.group_a" 2) -> pure ()
    Left err -> check ("reserved pin group: " ++ show err) False
    Right _ -> check "a pin outside the group's runs was accepted" False
  case placeReserved reservedRuns [(".text.group_a", 0), (".text.group_b", 0)] [0, 1] reservedSections of
    Left (PinRunRepeated ".text.group_a" ".text.group_b") -> pure ()
    Left err -> check ("repeated pin run: " ++ show err) False
    Right _ -> check "two pins on one run were accepted" False
  case placeReserved reservedRuns [] [0, 1] [Section ".text.group_a" 0xb0 4, Section ".text.group_b" 0xb0 4, Section ".text.group_c" 0xb0 4] of
    Left (SearchExhausted _) -> pure ()
    Left err -> check ("over-capacity reserved group: " ++ show err) False
    Right _ -> check "an over-capacity reserved group was placed" False
  case placeReserved [Extent (GuestAddress 0x2000) (GuestAddress 0x2064), Extent (GuestAddress 0x2100) (GuestAddress 0x2164)] []
        [0, 1] [Section ".text.pack_a" 60 4, Section ".text.pack_b" 60 4, Section ".text.pack_c" 80 4] of
    Left (SearchExhausted reasons) -> check "a group that fits by sum is refused by the packing search"
      (any ("reserved packing" `isPrefixOf`) reasons)
    Left err -> check ("unpackable reserved group: " ++ show err) False
    Right _ -> check "a group that fits by sum but cannot be packed was placed" False
  check "pinned entries parse"
    (case parseUnion (encodeUnion synthetic { unionA = (unionA synthetic) { mapEntries = [e { entryPinned = True } | e <- mapEntries (unionA synthetic)] } }) of
      Right parsed -> map entryPinned (mapEntries (unionA parsed)) == [True]
      Left _ -> False)
  check "reserved prefixes parse"
    (case parseUnion (encodeUnion synthetic { unionReserved = [(EventFlag, [".text.family_flag_"])] }) of
      Right parsed -> unionReserved parsed == [(EventFlag, [".text.family_flag_"])]
      Left _ -> False)
  let withExternals externals = synthetic { unionA = (unionA synthetic) { mapExternals = externals } }
  case parseUnionError (withExternals [External "held" (GuestAddress 0x40440) RetainedService]) of
    Just _ -> pure ()
    Nothing -> check "a retained external inside a carrier is refused" False
  case parseUnionError (withExternals [External "stray" (GuestAddress 0x40450) OwnedEntry]) of
    Just _ -> pure ()
    Nothing -> check "an owned external that is not an entry address is refused" False
  case parseUnionError (withExternals [External "entry" (GuestAddress 0x40430) OwnedEntry]) of
    Nothing -> pure ()
    Just err -> check ("an owned external on an entry address: " ++ err) False
  bank <- either (fail . show) pure (parseBank bankSymbolsText)
  let veneer domain at target = Veneer domain (GuestAddress at) (branchWord at target)
      bothDomains = [veneer DomainA 0x40430 familyA, veneer DomainB 0xd0430 familyB]
  check "veneers into each domain's own bank body are admitted"
    (fmap (map admittedTarget) (admitVeneers bankUnion bank bothDomains) == Right [familyA, familyB])
  expectLeft "a veneer whose target lies outside the admitted bank refuses"
    (\e -> case e of VeneerOutsideBank DomainA _ 0x40500 -> True; _ -> False)
    (admitVeneers bankUnion bank [veneer DomainA 0x40430 0x40500, veneer DomainB 0xd0430 familyB])
  expectLeft "a veneer targeting the other domain's bank body refuses"
    (\e -> case e of VeneerWrongDomain DomainA _ target -> target == familyB; _ -> False)
    (admitVeneers bankUnion bank [veneer DomainA 0x40430 familyB, veneer DomainB 0xd0430 familyB])
  expectLeft "a bank body without its veneer refuses"
    (\e -> case e of BankBodyWithoutVeneer DomainA _ -> True; _ -> False)
    (admitVeneers bankUnion bank [veneer DomainB 0xd0430 familyB])
  expectLeft "a loader word that is not a branch refuses as a veneer"
    (\e -> case e of VeneerNotBranch DomainB _ 0xe7f000f0 -> True; _ -> False)
    (admitVeneers bankUnion bank [veneer DomainA 0x40430 familyA, Veneer DomainB (GuestAddress 0xd0430) 0xe7f000f0])
  expectLeft "a veneer at an address that is no bank entry refuses"
    (\e -> case e of VeneerUndeclared _ -> True; _ -> False)
    (admitVeneers bankUnion bank (veneer DomainA 0x40434 familyA : bothDomains))
  expectLeft "a body outside the record's first body byte refuses"
    (\e -> case e of BankBoundsInvalid start _ -> start == bodyStart + 4; _ -> False)
    (parseBank (C.unlines [symbolRow (bodyStart + 4) 0 "__fixed_body_start", symbolRow bodyEnd 0 "__fixed_body_end"]))
  case withLink bankUnion (bankLinked familyA familyB) of
    Left err -> check ("bank-entry platform admission: " ++ show err) False
    Right (source, _, staged) -> do
      let held :: Domain -> Word32 -> Word32
          held domain at = U.word32At (sourceLoaders source M.! domain) (fromIntegral (at - (if domain == DomainA then 0x40000 else 0xd0000)))
      check "the platform stage leaves bank-entry words for the fixed-image stager"
        (stagedBankEntries staged == [BankEntryRow (GuestAddress 0x40430) (held DomainA 0x40430) (branchWord 0x40430 familyA), BankEntryRow (GuestAddress 0xd0430) (held DomainB 0xd0430) (branchWord 0xd0430 familyB)])
      check "the staged loader keeps the source word at the bank entry"
        (U.word32At (stagedLoader staged DomainA) 0x430 == held DomainA 0x40430)
  expectLeft "a linked veneer out of the bank refuses platform admission"
    (\e -> case e of BankRejected (VeneerOutsideBank DomainB _ _) -> True; _ -> False)
    (withLink bankUnion (bankLinked familyA Fixed.imageLimit))
  expectLeft "a linked veneer into the other domain's body refuses platform admission"
    (\e -> case e of BankRejected (VeneerWrongDomain DomainB _ target) -> target == familyA; _ -> False)
    (withLink bankUnion (bankLinked familyA familyA))
  check "bank entry bodies parse"
    (case parseUnion (encodeUnion bankUnion) of
      Right parsed -> map entryBody (mapEntries (unionA parsed)) == [Aggregate.BankBody]
      Left _ -> False)
  case parseUnionError bankUnion { unionB = (unionB bankUnion) { mapEntries = [e { entrySymbol = "family_a" } | e <- mapEntries (unionB bankUnion)] } } of
    Just _ -> pure ()
    Nothing -> check "a bank symbol shared by both domains is refused" False
  count <- readIORef failures
  if count == 0 then putStrLn "platform-tests: passed" else putStrLn ("platform-tests: " ++ show count ++ " failures") >> fail "platform-tests failed"

xorByte :: Word8 -> Word8 -> Word8
xorByte = xor

parseUnionError :: Union -> Maybe String
parseUnionError union = case parseUnion (encodeUnion union) of
  Left err -> Just (show err)
  Right _ -> Nothing

encodeUnion :: Union -> B.ByteString
encodeUnion union = C.pack ("{\"schema\":1,\"fill_word\":\"0xe7f000f0\"" ++ reservedJson ++ ",\"domains\":{\"a\":" ++ domainJson (unionA union) ++ ",\"b\":" ++ domainJson (unionB union) ++ "}}")
  where
    reservedJson = case unionReserved union of
      [] -> ""
      groups -> ",\"reserved_prefixes\":{" ++ comma ["\"" ++ groupLabel g ++ "\":" ++ list (map (\name -> "\"" ++ name ++ "\"") names) | (g, names) <- groups] ++ "}"
    domainJson dm = "{\"loader_base\":\"" ++ addressText (mapBase dm) ++ "\",\"loader_size\":" ++ show (mapSize dm) ++ ",\"entries\":" ++ list (map entryJson (mapEntries dm)) ++ ",\"carriers\":" ++ list (map carrierJson (mapCarriers dm)) ++ ",\"externals\":" ++ list (map externalJson (mapExternals dm)) ++ ",\"demand\":" ++ list (map demandJson (mapDemand dm)) ++ ",\"stock_words\":" ++ list [show (addressText word) | word <- mapStockWords dm] ++ "}"
    list xs = "[" ++ comma xs ++ "]"
    comma [] = ""
    comma [x] = x
    comma (x : xs) = x ++ "," ++ comma xs
    entryJson e = "{\"group\":\"" ++ groupLabel (entryGroup e) ++ "\",\"name\":\"" ++ entryName e ++ "\",\"address\":\"" ++ addressText (entryAddress e) ++ "\",\"symbol\":\"" ++ entrySymbol e ++ "\",\"section\":\"" ++ entrySection e ++ "\",\"veneer\":\"" ++ entryVeneer e ++ "\"" ++ (if entryPinned e then ",\"pinned\":true" else "") ++ (if entryBody e == Aggregate.BankBody then ",\"body\":\"bank\"" else "") ++ "}"
    carrierJson c = "{\"group\":\"" ++ groupLabel (carrierGroup c) ++ "\",\"start\":\"" ++ addressText (extentStart (carrierExtent c)) ++ "\",\"end\":\"" ++ addressText (extentEnd (carrierExtent c)) ++ "\"}"
    externalJson e = "{\"name\":\"" ++ externalName e ++ "\",\"address\":\"" ++ addressText (externalAddress e) ++ "\",\"kind\":\"" ++ kindText (externalKind e) ++ "\"}"
    kindText OwnedEntry = "owned"
    kindText RetainedService = "retained"
    kindText ScratchEntry = "scratch"
    demandJson d = "{\"group\":\"" ++ groupLabel (demandGroup d) ++ "\",\"symbol\":\"" ++ demandSymbol d ++ "\",\"bytes\":" ++ show (demandBytes d) ++ "}"
    addressText (GuestAddress value) = "0x" ++ hex value
