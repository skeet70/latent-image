{-# LANGUAGE OverloadedStrings #-}
-- | kernel-stack ENTRIES_JSON OUTPUT ELF...: the deepest kernel path from each entry, over the kernel links of one camera
-- image, and core 0's interrupt frames. Where two links hold an address, the first one named does.
module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (forM, unless)
import Data.Aeson (FromJSON (parseJSON), Value, eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import qualified Data.Aeson.Key as K
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import qualified EngineStack as S
import qualified FujiAF.Host as H
import qualified StackWalk as W
import System.Environment (getArgs)

data Inputs = Inputs [Word32] S.StackTable

instance FromJSON Inputs where
  parseJSON = withObject "kernel stack inputs" $ \o -> do
    addresses <- o .: "entries"
    unless (not (null addresses) && length addresses == Set.size (Set.fromList addresses)) (fail "missing or duplicate entry addresses")
    Inputs addresses <$> (o .: "table" >>= S.parseStackTable)

-- | A link's functions; its entry words that only branch into the bank are followed as published branches.
stackImage :: ELF.Elf -> S.StackImage
stackImage elf = S.StackImage elf $ \address -> case Map.lookupLE address code of
  Just (start, size) -> address - start < size
  Nothing -> False
  where
    code = Map.fromList [(ELF.symbolValue s, ELF.symbolSize s) | s <- ELF.elfSymbols elf, ELF.symbolKind s == ELF.FunctionSymbol, ELF.symbolSize s > 0, ELF.symbolSection s /= ELF.Absolute]

frameValue :: S.StackFrame -> Value
frameValue frame = object ["symbol" .= S.frameSymbol frame, "entry" .= S.frameEntry frame, "bytes" .= S.frameBytes frame]

entryName :: [ELF.Elf] -> Word32 -> Either String String
entryName elves address =
  case [ELF.symbolName s | elf <- elves, s <- ELF.elfSymbols elf, ELF.symbolValue s == address, ELF.symbolSize s > 0, ELF.symbolSection s /= ELF.Absolute, take 1 (ELF.symbolName s) /= "$"] of
    name : _ -> Right name
    [] -> Left ("no kernel link holds an entry at " ++ show address)

-- | The vector's two pushes in stock's loader A and the scheduler's save.
interruptOverhead :: [ELF.Elf] -> IO Value
interruptOverhead elves = do
  (elf, save) <- case [(elf, ELF.symbolValue s + 0x34) | elf <- elves, s <- ELF.elfSymbols elf, ELF.symbolName s == "xm1_rtos_scheduler_irq_return"] of
    [found] -> pure found
    _ -> H.failH "missing or duplicate IRQ-return scheduler entry"
  word <- maybe (H.failH "missing scheduler IRQ save instruction") pure (ELF.wordAt elf save)
  let sites = [(0x4020c, 0xe92dd00f), (0x40230, 0xe92d0002), (save, word)]
  reserves <- mapM (\(pc, instruction) -> case W.classify W.Permissive pc instruction of
    W.Reserve bytes -> pure bytes
    _ -> H.failH ("non-reserving IRQ overhead instruction at " ++ show pc)) sites
  unless (reserves == [28, 4, 32] && word == 0xe92d0ff0) (H.failH "IRQ overhead does not match the vector and scheduler save")
  pure (object ["bytes" .= sum reserves, "sites" .=
    [object ["address" .= pc, "word" .= instruction, "bytes" .= bytes] | ((pc, instruction), bytes) <- zip sites reserves]])

main :: IO ()
main = getArgs >>= \args -> case args of
  inputsPath : output : paths@(_ : _) -> do
    Inputs addresses table <- B.readFile inputsPath >>= either H.failH pure . eitherDecodeStrict'
    files <- mapM B.readFile paths
    elves <- mapM (either H.failH pure . ELF.parseElf) files
    results <- forM (zip addresses (S.stackLinkedPaths (map stackImage elves) table (map S.StackEntryAddress addresses))) $ \(address, result) -> do
      name <- either H.failH pure (entryName elves address)
      bound <- either (\refusal -> H.failH (name ++ ": " ++ show refusal)) pure result
      pure (K.fromString name .= object ["address" .= address, "stack_bytes" .= S.pathBytes bound, "worst_path" .= map frameValue (S.pathFrames bound)])
    irq <- interruptOverhead elves
    L.writeFile output (encode (object
      ["schema" .= (2 :: Int), "elf_sha256" .= map (sha256Hex . sha256) files, "interrupt_overhead" .= irq, "entries" .= object results]))
  _ -> H.failH "usage: kernel-stack ENTRIES_JSON OUTPUT ELF..."
