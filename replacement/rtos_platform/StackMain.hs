{-# LANGUAGE OverloadedStrings #-}
module Main where

import qualified A32
import qualified ArmElf as ELF
import Control.Monad (forM, unless)
import Data.Aeson (FromJSON (parseJSON), Value, eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import qualified Data.Aeson.Key as K
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (isPrefixOf)
import qualified Data.Set as Set
import Data.Word (Word32)
import qualified Data.Map.Strict as Map
import Emulation.Sha256 (sha256, sha256Hex)
import qualified EngineStack as S
import qualified FujiAF.Host as H
import Replacement.RtosPlatform.Aggregate
import qualified StackWalk as W
import System.Environment (getArgs)

newtype Roots = Roots [Word32]

data Inputs = Inputs
  { inputRoots :: Roots
  , inputTable :: S.StackTable
  }

instance FromJSON Inputs where
  parseJSON = withObject "platform stack inputs" $ \o -> do
    addresses <- o .: "entries"
    unless (not (null addresses) && length addresses == Set.size (Set.fromList addresses)) (fail "missing or duplicate platform entry addresses")
    Inputs (Roots addresses) <$> (o .: "table" >>= S.parseStackTable)

data Mode = Inventory | Bounds | Export deriving (Eq)

data Domain = A | B

readElf :: FilePath -> IO (ELF.Elf, String)
readElf file = do
  bytes <- B.readFile file
  elf <- either H.failH pure (ELF.parseElf bytes)
  pure (elf, sha256Hex (sha256 bytes))

inside :: (ELF.Section -> Bool) -> ELF.Elf -> Word32 -> Bool
inside select elf = \address -> case Map.lookupLE address code of
  Just (start, size) -> address - start < size
  Nothing -> False
  where
    code = Map.fromList [(ELF.sectionAddress s, ELF.sectionSize s) | s <- ELF.elfSections elf, ELF.sectionExecutable s, select s]

image :: (ELF.Section -> Bool) -> ELF.Elf -> S.StackImage
image select elf = S.StackImage elf (inside select elf)

stackImages :: ELF.Elf -> ELF.Elf -> [S.StackImage]
stackImages loader bank =
  [ image ((".placed." `isPrefixOf`) . ELF.sectionName) loader
  , image (not . (".entry" `isPrefixOf`) . ELF.sectionName) bank
  ]

frameValue :: S.StackFrame -> Value
frameValue frame = object ["symbol" .= S.frameSymbol frame, "entry" .= S.frameEntry frame, "bytes" .= S.frameBytes frame]

siteValue :: S.RegisterSite -> Value
siteValue site = object
  [ "symbol" .= S.transferSymbol site, "offset" .= S.transferOffset site
  , "address" .= S.transferAddress site, "word" .= S.transferWord site
  , "register" .= A32.regName (S.transferRegister site), "links" .= S.transferLinks site ]

entryResults :: [S.StackImage] -> [CarrierEntry] -> S.StackTable -> Mode -> IO Value
entryResults images entries table mode = do
  let roots = map (S.StackEntryAddress . carrierEntryAddress) entries
      refusalValue refusal = ["refusal" .= show refusal]
      pathValue bound = ["stack_bytes" .= S.pathBytes bound, "worst_path" .= map frameValue (S.pathFrames bound)]
  results <- case mode of
    Inventory -> pure [ (entry, either refusalValue inventoryFields result)
                      | (entry, result) <- zip entries (S.stackLinkedInventory images (Just table) roots) ]
    _ -> forM (zip entries (S.stackLinkedPaths images table roots)) $ \(entry, result) -> case result of
      Right bound -> pure (entry, pathValue bound)
      Left refusal | mode == Bounds -> pure (entry, refusalValue refusal)
      Left refusal -> H.failH (carrierEntrySymbol entry ++ ": " ++ show refusal)
  pure (object [K.fromString (carrierEntrySymbol entry) .= object ("address" .= carrierEntryAddress entry : fields) | (entry, fields) <- results])
  where
    inventoryFields found =
      [ "sites" .= map siteValue (S.inventoryRegisters found)
      , "direct_retained_sites" .=
        [object ["address" .= S.directAddress site, "target" .= S.directTarget site] | site <- S.inventoryDirect found]
      ]

interruptOverhead :: Domain -> ELF.Elf -> IO Value
interruptOverhead domain loader = do
  save <- case [ELF.symbolValue s | s <- ELF.elfSymbols loader, ELF.symbolName s == "xm1_rtos_scheduler_irq_return"] of
    [entry] -> pure (entry + 0x34)
    _ -> H.failH "missing or duplicate IRQ-return scheduler entry"
  word <- maybe (H.failH "missing scheduler IRQ save instruction") pure (ELF.wordAt loader save)
  let vector = case domain of A -> 0x40204; B -> 0xd0204
      sites = [(vector + 8, 0xe92dd00f), (vector + 44, 0xe92d0002), (save, word)]
  reserves <- traverse (\(pc, instruction) -> case W.classify W.Permissive pc instruction of
    W.Reserve bytes -> pure bytes
    _ -> H.failH ("non-reserving IRQ overhead instruction at " ++ show pc)) sites
  unless (reserves == [28, 4, 32] && word == 0xe92d0ff0) (H.failH "IRQ overhead does not match the admitted vector and scheduler save")
  pure (object ["bytes" .= sum reserves, "sites" .=
    [object ["address" .= pc, "word" .= instruction, "bytes" .= bytes] | ((pc, instruction), bytes) <- zip sites reserves]])

oneDomain :: CarrierUnion -> Domain -> ELF.Elf -> FilePath -> FilePath -> Mode -> IO Value
oneDomain catalog domain bank loaderPath inputsPath mode = do
  (loader, digest) <- readElf loaderPath
  bytes <- B.readFile inputsPath
  Inputs (Roots addresses) table <- either H.failH pure (eitherDecodeStrict' bytes)
  let published = case domain of A -> carrierEntriesA catalog; B -> carrierEntriesB catalog
  entries <- forM addresses $ \address -> case filter ((== address) . carrierEntryAddress) published of
    [entry] -> pure entry
    _ -> H.failH ("missing or duplicate carrier entry at " ++ show address)
  results <- entryResults (stackImages loader bank) entries table mode
  irq <- interruptOverhead domain loader
  pure (object ["elf_sha256" .= digest, "interrupt_overhead" .= irq, "entries" .= results])

main :: IO ()
main = getArgs >>= \args -> case args of
  ["inventory", carriers, bankPath, loaderA, inputsA, loaderB, inputsB, output] -> run Inventory carriers bankPath loaderA inputsA loaderB inputsB output
  ["bounds", carriers, bankPath, loaderA, inputsA, loaderB, inputsB, output] -> run Bounds carriers bankPath loaderA inputsA loaderB inputsB output
  [carriers, bankPath, loaderA, inputsA, loaderB, inputsB, output] -> run Export carriers bankPath loaderA inputsA loaderB inputsB output
  _ -> H.failH "usage: platform-stack [inventory|bounds] CARRIERS BANK LOADER_A INPUTS_A LOADER_B INPUTS_B OUTPUT"
  where
    run diagnostic carriers bankPath loaderA inputsA loaderB inputsB output = do
      catalog <- B.readFile carriers >>= either H.failH pure . parseCarrierUnion
      (bank, bankDigest) <- readElf bankPath
      a <- oneDomain catalog A bank loaderA inputsA diagnostic
      b <- oneDomain catalog B bank loaderB inputsB diagnostic
      L.writeFile output (encode (object ["schema" .= (1 :: Int), "bank_elf_sha256" .= bankDigest, "a" .= a, "b" .= b]))
