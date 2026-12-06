{-# LANGUAGE OverloadedStrings #-}
module Replacement.Saclac.OwnerRelease (ReleaseReceipt(..), verifyReleaseLayout, proveTuples) where

import Control.Monad (unless)
import Data.Aeson (FromJSON(..), withObject, (.:), (.:?))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (isAlphaNum, isDigit, isSpace)
import Data.List (sort)
import Data.List (isPrefixOf)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Replacement.Saclac.OwnerLayout
import System.Exit (ExitCode(..))
import System.Process (readProcessWithExitCode)
import qualified Text.ParserCombinators.ReadP as P
import Text.Read (readMaybe)

data ReleaseReceipt = ReleaseReceipt
  { releaseElfHash :: String
  , debugElfHash :: String
  , releaseLayoutHash :: String
  -- | The compiler that wrote the transcript: its path and SHA-256.
  , releaseRustc :: Maybe (FilePath, String)
  }

instance FromJSON ReleaseReceipt where
  parseJSON = withObject "rustc layout receipt" $ \row -> do
    path <- row .:? "rustc_path"
    hash <- row .:? "rustc_sha256"
    ReleaseReceipt <$> row .: "release_elf_sha256" <*> row .: "debug_elf_sha256" <*> row .: "release_layout_sha256"
      <*> pure ((,) <$> path <*> hash)

data Row = Member String Int | Variant String Int | Pad Int | EndPad Int | Discriminant Int
  deriving (Eq, Show)

data Shape = Shape [MemberFact] [VariantFact] (Maybe Span) deriving (Eq, Ord, Show)

newtype TupleProof = TupleProof String

verifyReleaseLayout :: B.ByteString -> LayoutRoot -> Either String (Int, [TupleProof])
verifyReleaseLayout transcript root = do
  receipts <- parseReceipt (map C.unpack (C.lines transcript))
  dwarfs <- layoutFacts root
  unless (not (null dwarfs)) (Left "DWARF root contains no layout facts")
  let (tuples, records) = foldr classify ([], []) dwarfs
  tupleProofs <- mapM tupleProof tuples
  case [problem | Just problem <- map (mismatch receipts) records] of
    [] -> pure (length dwarfs, tupleProofs)
    problems -> Left (show (length problems) ++ " release layout mismatches:\n" ++ unlines (take 25 problems))
 where
  classify fact@(TypeFact name _ _ _ _) (tuples, records)
    | "(" `isPrefixOf` name = (fact : tuples, records)
    | otherwise = (tuples, fact : records)
  mismatch receipts (TypeFact name size fields variants tag)
    | S.member fact candidates = Nothing
    | otherwise = Just (name ++ ": DWARF " ++ show fact ++ "; rustc " ++ show (S.toList candidates))
   where
    fact = shape fields variants tag
    candidates = M.findWithDefault S.empty (canonicalName name, size) receipts

tupleProof :: TypeFact -> Either String TupleProof
tupleProof (TypeFact name width fields [] Nothing) = do
  types <- case [types | (types, "") <- P.readP_to_S (tuple <* P.eof) (filter (not . isSpace) name)] of
    [types] -> pure types
    _ -> Left ("release tuple has no independently compilable primitive layout: " ++ name)
  let typ = "(" ++ concatMap (++ ",") types ++ ")"
      members = M.fromList [(memberName field, area) | MemberFact field area <- fields]
  unless (M.size members == length fields && length types == length fields) (Left ("invalid tuple member set: " ++ name))
  checks <- mapM (check typ members) (zip [0 :: Int ..] types)
  pure (TupleProof (unlines (assertEq ("core::mem::size_of::<" ++ typ ++ ">()") width : concat checks)))
 where
  tuple = P.between (P.char '(') (P.char ')') (P.sepBy1 primitive (P.char ',') <* P.option ',' (P.char ','))
  primitive = do
    name' <- P.munch1 isAlphaNum
    if name' `elem` ["bool", "char", "u8", "u16", "u32", "u64", "u128", "usize",
                     "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64"]
      then pure name' else P.pfail
  check typ members (index, fieldType') = do
    let field = show index
    area <- maybe (Left ("missing tuple field " ++ field ++ " in " ++ name)) Right (M.lookup field members)
    pure [assertEq ("core::mem::offset_of!(" ++ typ ++ "," ++ field ++ ")") (start area),
          assertEq ("core::mem::size_of::<" ++ fieldType' ++ ">()") (bytes area)]
  assertEq expression n = "assert!(" ++ expression ++ " == " ++ show n ++ ");"
tupleProof (TypeFact name _ _ _ _) = Left ("invalid tuple variant layout: " ++ name)

proveTuples :: FilePath -> [TupleProof] -> IO (Either String ())
proveTuples compiler proofs = do
  let program = unlines ("#![no_std]" : "const _: () = {" : [assertions | TupleProof assertions <- proofs] ++ ["};"])
      flags = ["--target=armv7r-none-eabi", "--edition=2021", "--crate-name=xm1_owner_tuple_layout",
        "-Ctarget-cpu=cortex-r4f", "-Cpanic=abort", "-Copt-level=3", "--crate-type=lib", "--emit=mir", "-o", "-", "-"]
  (code, _, err) <- readProcessWithExitCode compiler flags program
  pure $ case code of
    ExitSuccess -> Right ()
    ExitFailure _ -> Left ("release tuple layout differs from DWARF:\n" ++ err)

parseReceipt :: [String] -> Either String (M.Map (String, Int) (S.Set Shape))
parseReceipt = go M.empty
 where
  go records [] = pure records
  go records (header : rest) = do
    (name, size) <- namedRow "type:" header
    let (children, more) = break ("print-type-size type:" `starts`) rest
    rows <- mapM parseRow children
    evidence <- layout size rows
    go (M.insertWith S.union (canonicalName name, size) (S.singleton evidence) records) more
  starts prefix text = take (length prefix) text == prefix

parseRow :: String -> Either String Row
parseRow text = case words text of
  "print-type-size" : "field" : _ -> uncurry Member <$> namedRow "field" text
  "print-type-size" : "variant" : _ -> uncurry Variant <$> namedRow "variant" text
  ["print-type-size", "padding:", width, "bytes"] -> Pad <$> natural width
  ["print-type-size", "end", "padding:", width, "bytes"] -> EndPad <$> natural width
  ["print-type-size", "discriminant:", width, "bytes"] -> Discriminant <$> natural width
  _ -> Left ("invalid rustc layout row: " ++ text)

namedRow :: String -> String -> Either String (String, Int)
namedRow kind text = case break (== '`') text of
  (label, '`' : rest) | words label == ["print-type-size", kind] -> case break (== '`') rest of
    (name, '`' : ':' : counts) -> case words counts of
      width : unit : _ | unit `elem` ["bytes", "bytes,"] -> (name,) <$> natural width
      _ -> malformed
    _ -> malformed
  _ -> malformed
 where
  malformed = Left ("invalid rustc layout " ++ kind ++ " row: " ++ text)

natural :: String -> Either String Int
natural digits = case readMaybe digits of
  Just number | number >= 0 -> pure number
  _ -> Left ("invalid rustc layout byte count: " ++ digits)

layout :: Int -> [Row] -> Either String Shape
layout size rows = do
  let (tag, rest) = case rows of
        Discriminant width : tailRows -> (Just (Span 0 width), tailRows)
        _ -> (Nothing, rows)
      base = maybe 0 bytes tag
  case rest of
    Variant {} : _ -> do
      variants <- variantRows base rest
      pure (shape [] variants tag)
    _ -> do
      (fields, end) <- memberRows base rest
      unless (end == size || null fields) (Left "rustc member extents do not sum to type width")
      pure (shape fields [] tag)
 where
  variantRows _ [] = pure []
  variantRows _ [EndPad _] = pure []
  variantRows base (Variant name width : rest) = do
    let (body, after) = span isMember rest
    (fields, end) <- memberRows base body
    unless (end <= base + width && base + width <= size) (Left ("rustc variant exceeds type width: " ++ name))
    ((VariantFact name fields) :) <$> variantRows base after
  variantRows _ _ = Left "rustc variants have unexpected rows"
  isMember row = case row of
    Member {} -> True
    Pad {} -> True
    _ -> False
  memberRows base = go base []
  go offset fields [] = pure (fields, offset)
  go offset fields (Member name width : rest) = go (offset + width) (MemberFact name (Span offset width) : fields) rest
  go offset fields (Pad width : rest) = go (offset + width) fields rest
  go offset fields [EndPad width] = pure (fields, offset + width)
  go _ _ _ = Left "rustc fields have unexpected rows"

shape :: [MemberFact] -> [VariantFact] -> Maybe Span -> Shape
shape fields variants = Shape (members fields) (sort (map variant variants))
 where
  variant (VariantFact name entries) = VariantFact name (members entries)
  members = sort . map (\(MemberFact name area) -> MemberFact (memberName name) area)

memberName :: String -> String
memberName ('.' : rest) = rest
memberName ('_' : '_' : rest) | all isDigit rest = rest
memberName name = name

canonicalName :: String -> String
canonicalName = clean . erasePaths
 where
  clean ('<' : '>' : rest) = clean rest
  clean (',' : '>' : rest) = '>' : clean rest
  clean (c : rest) = c : clean rest
  clean [] = []
  erasePaths [] = []
  erasePaths ('\'' : rest) = case dropWhile ident rest of
    ',' : more -> erasePaths more
    more -> erasePaths more
  erasePaths text@(first : rest)
    | isSpace first = erasePaths rest
    | ident first = case span ident text of
        (_, ':' : ':' : more@(next : _)) | ident next -> erasePaths more
        (component, more) -> component ++ erasePaths more
    | otherwise = first : erasePaths rest

ident :: Char -> Bool
ident c = isAlphaNum c || c == '_'
