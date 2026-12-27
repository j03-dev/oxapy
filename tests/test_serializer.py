import pytest

from oxapy import serializer


def test_serializer_basic():
    class Cred(serializer.Serializer):
        email = serializer.EmailField()
        password = serializer.CharField(min_length=8)

    cred = Cred('{"email": "test@gmail.com", "password": "password"}')
    cred.is_valid()
    assert cred.validated_data["email"] == "test@gmail.com"

    with pytest.raises(serializer.ValidationException):
        cred.raw_data = '{"email": "invalid", "password": "password"}'
        cred.is_valid()


def test_nested_serializer():
    class Dog(serializer.Serializer):
        name = serializer.CharField()
        toys = serializer.CharField(many=True, nullable=True)

    class User(serializer.Serializer):
        email = serializer.EmailField()
        password = serializer.CharField(min_length=8)
        dog = Dog(nullable=True)

    user = User(
        '{"email": "test@gmail.com", "password": "password", "dog":{"name":"boby","toys":null}}'
    )
    user.is_valid()


def test_schema_cache_distinguishes_same_named_classes_in_different_modules():
    UserA = type(
        "UserSerializer",
        (serializer.Serializer,),
        {
            "__module__": "module_a",
            "email": serializer.EmailField(),
        },
    )
    UserB = type(
        "UserSerializer",
        (serializer.Serializer,),
        {
            "__module__": "module_b",
            "age": serializer.IntegerField(),
        },
    )

    a = UserA('{"email": "test@gmail.com"}')
    a.is_valid()
    assert a.validated_data["email"] == "test@gmail.com"

    b = UserB('{"age": 42}')
    b.is_valid()
    # A collision with module_a's schema would have rejected "age".
    assert b.validated_data["age"] == 42

    with pytest.raises(serializer.ValidationException):
        invalid_b = UserB('{"email": "test@gmail.com"}')
        invalid_b.is_valid()


def test_schema_cache_distinguishes_nullable():
    class Child(serializer.Serializer):
        name = serializer.CharField()

    class NullableParent(serializer.Serializer):
        child = Child(nullable=True)

    class NonNullableParent(serializer.Serializer):
        child = Child()

    ok = NullableParent('{"child": null}')
    ok.is_valid()

    with pytest.raises(serializer.ValidationException):
        bad = NonNullableParent('{"child": null}')
        bad.is_valid()

    ok2 = NonNullableParent('{"child": {"name": "boby"}}')
    ok2.is_valid()


def test_validator_is_reused_and_validation_still_works():
    class UserSerializer(serializer.Serializer):
        email = serializer.EmailField()

    for _ in range(10):
        valid = UserSerializer('{"email": "test@gmail.com"}')
        valid.is_valid()
        assert valid.validated_data["email"] == "test@gmail.com"

        invalid = UserSerializer('{"email": "invalid"}')
        with pytest.raises(serializer.ValidationException):
            invalid.is_valid()


def test_self_referential_serializer_schema_does_not_recurse_forever():
    class Node(serializer.Serializer):
        name = serializer.CharField()

    Node.child = Node(required=False, nullable=True)

    schema = Node().schema()
    assert schema["properties"]["name"]["type"] == "string"

    node = Node('{"name": "root"}')
    node.is_valid()


def test_read_write_only_fields():
    class UserSerializer(serializer.Serializer):
        id = serializer.CharField(read_only=True, nullable=True, required=False)
        name = serializer.CharField()
        password = serializer.CharField(write_only=True)

    user_serializer = UserSerializer(
        '{"id": null, "name": "joe", "password": "password"}'
    )
    user_serializer.is_valid()
    assert user_serializer.validated_data == {"name": "joe", "password": "password"}
